//! Runs `csv2xlsx` and reads what it wrote back with `xlsx2csv`.

use std::path::PathBuf;
use std::process::{Command, Output};

fn data(name: &str) -> String {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/data")
        .join(name);
    path.to_str().expect("path").to_string()
}

fn write(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_csv2xlsx"))
        .args(args)
        .output()
        .expect("run")
}

fn read(args: &[&str]) -> String {
    let out = Command::new(env!("CARGO_BIN_EXE_xlsx2csv"))
        .args(args)
        .output()
        .expect("run");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).expect("text")
}

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("guest-office-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("directory");
    dir
}

#[test]
fn sheets_from_csv_with_kinds_names_and_formulas() {
    let dir = scratch("write");
    let out = dir.join("out.xlsx");
    let out = out.to_str().expect("path");
    let wrote = write(&[
        "--header",
        "--formulas",
        out,
        &data("sales.csv"),
        "--sheet",
        "Notes/2026",
        &data("semicolons.csv"),
    ]);
    assert_eq!(
        String::from_utf8_lossy(&wrote.stdout),
        "wrote 7 rows in 2 sheets\n"
    );
    assert_eq!(read(&["--sheets", out]), "sales\nNotes_2026\n");
    // Dates and times are dates again, a number with zeros in front and one
    // of twenty digits are still what they were, an empty line is a row, and
    // a formula has no value until a spreadsheet program computes it.
    assert_eq!(
        read(&[out]),
        "Date,When,Item,Price,Qty,Total,Paid,Code\n\
         2026-12-17,2026-12-17 08:30:00,\"Widget \"\"A\"\", large & <new>\",19.99,3,,TRUE,007\n\
         2025-02-28,2025-02-28 23:59:00,\"two\nlines\",-0.5,10,,FALSE,12345678901234567890\n\
         \n\
         1900-02-28,\" padded \",1e3,,,,,\n"
    );
    assert_eq!(read(&[out, "2"]), "name;note\ncafé;a,b\n");

    // Without --formulas a field that begins with = is text; with another
    // delimiter the fields are parted by it.
    assert!(
        write(&["--delimiter", ";", out, &data("semicolons.csv")])
            .status
            .success()
    );
    assert_eq!(read(&[out]), "name,note\ncafé,\"a,b\"\n");
    assert!(write(&[out, &data("sales.csv")]).status.success());
    assert!(read(&[out]).contains(",19.99,3,=D2*E2,TRUE,007\n"));
    // Every field as text.
    assert!(write(&["--text", out, &data("sales.csv")]).status.success());
    assert!(read(&[out]).contains("\n2026-12-17,2026-12-17 08:30:00,"));
    std::fs::remove_dir_all(&dir).expect("remove");
}

#[test]
fn many_rows_come_back_as_they_went_in() {
    // More than one block of compressed data, and quotes, breaks and
    // spaces in every place of a field.
    let dir = scratch("many");
    let (csv, out) = (dir.join("in.csv"), dir.join("out.xlsx"));
    let mut text = String::new();
    for i in 0..40_000u32 {
        let word = match i % 5 {
            0 => format!("\"say \"\"{i}\"\"\""),
            1 => format!("\"a,{i}\""),
            2 => format!("\"line\n{i}\""),
            3 => format!("\" {i} \""),
            _ => format!("x{i}"),
        };
        text.push_str(&format!(
            "{i},{word},{}.5,2026-12-{:02},{}\n",
            i % 977,
            i % 28 + 1,
            if i % 2 == 0 { "TRUE" } else { "FALSE" }
        ));
    }
    std::fs::write(&csv, &text).expect("write");
    let (csv, out) = (csv.to_str().expect("path"), out.to_str().expect("path"));
    let wrote = write(&[out, csv]);
    assert_eq!(
        String::from_utf8_lossy(&wrote.stdout),
        "wrote 40000 rows in 1 sheets\n"
    );
    assert!(read(&[out]) == text);
    // Compressed: the XML of these rows is some four times the CSV.
    assert!(std::fs::metadata(out).expect("size").len() < 2 * text.len() as u64);
    std::fs::remove_dir_all(&dir).expect("remove");
}

#[test]
fn any_input_gives_a_file_or_an_error_not_a_crash() {
    let dir = scratch("odd");
    let (csv, out) = (dir.join("in.csv"), dir.join("out.xlsx"));
    let (csv_path, out_path) = (csv.to_str().expect("path"), out.to_str().expect("path"));
    let wide = "x,".repeat(16_385);
    let cases: Vec<Vec<u8>> = vec![
        Vec::new(),
        b"\n\n\n".to_vec(),
        b"\"never closed, \"\" and on\n1,2".to_vec(),
        b"\xff\xfe not text \x00\x01,\"\"\"\",\"\r\n\"x\r1".to_vec(),
        b"\xef\xbb\xbfa,b\r\n1,2\r\n".to_vec(),
        b"9999-99-99,2026-02-30,2026-12-17 25:00:00,1e,--1,1.,.5,1e9999,-".to_vec(),
        wide.clone().into_bytes(),
    ];
    for (i, case) in cases.iter().enumerate() {
        std::fs::write(&csv, case).expect("write");
        let ended = write(&["--header", "--formulas", out_path, csv_path]);
        let code = ended.status.code();
        assert!(matches!(code, Some(0 | 1)), "case {i}: {code:?}");
        if code == Some(0) {
            // What was written is a workbook that can be read.
            read(&[out_path]);
        }
    }
    std::fs::write(&csv, &wide).expect("write");
    let refused = write(&[out_path, csv_path]);
    assert!(
        String::from_utf8_lossy(&refused.stderr).contains("at most 1048576 rows and 16384 columns")
    );
    std::fs::write(&csv, b"\xef\xbb\xbfa,b\r\n1,2\r\n").expect("write");
    assert!(
        write(&[
            out_path, "--sheet", "[x]", csv_path, csv_path, "--sheet", "IN", csv_path
        ])
        .status
        .success()
    );
    assert_eq!(read(&["--sheets", out_path]), "_x_\nin\nIN (2)\n");
    assert_eq!(read(&[out_path]), "a,b\n1,2\n");
    assert_eq!(write(&[]).status.code(), Some(2));
    assert_eq!(write(&[out_path]).status.code(), Some(2));
    assert_eq!(
        write(&[out_path, "/nonexistent.csv"]).status.code(),
        Some(1)
    );
    std::fs::remove_dir_all(&dir).expect("remove");
}
