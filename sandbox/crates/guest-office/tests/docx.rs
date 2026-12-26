//! Runs `docx2txt` and `docxfill` on the documents of `tests/data` and
//! compares what they give with the text beside each. The documents are
//! made by `make.py` there, but `libreoffice.docx` and `libreoffice.xlsx`,
//! which LibreOffice 26 wrote from a page of HTML and a CSV file.

use std::path::PathBuf;
use std::process::{Command, Output};

fn data(name: &str) -> String {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/data")
        .join(name);
    path.to_str().expect("path").to_string()
}

fn run(program: &str, args: &[&str]) -> Output {
    let path = match program {
        "docx2txt" => env!("CARGO_BIN_EXE_docx2txt"),
        "docxfill" => env!("CARGO_BIN_EXE_docxfill"),
        _ => env!("CARGO_BIN_EXE_xlsx2csv"),
    };
    Command::new(path).args(args).output().expect("run")
}

fn gives(program: &str, args: &[&str], expected: &str) {
    let out = run(program, args);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let wanted = std::fs::read(data(expected)).expect("expected");
    assert!(
        out.stdout == wanted,
        "{expected}: got\n{}",
        String::from_utf8_lossy(&out.stdout)
    );
}

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("guest-office-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("directory");
    dir
}

#[test]
fn a_contract_as_text() {
    // Headings by style, clauses numbered as Word numbers them, a table,
    // footnotes, a text box, fields; tracked changes read as accepted.
    gives("docx2txt", &[&data("contract.docx")], "contract.txt");
    gives("docx2txt", &[&data("bare.docx")], "bare.txt");
}

#[test]
fn tracked_changes_and_comments_when_asked_for() {
    gives(
        "docx2txt",
        &["--changes", "--comments", &data("contract.docx")],
        "contract.changes.txt",
    );
}

#[test]
fn files_written_by_libreoffice() {
    gives("docx2txt", &[&data("libreoffice.docx")], "libreoffice.txt");
    gives("xlsx2csv", &[&data("libreoffice.xlsx")], "libreoffice.csv");
    let text = std::fs::read_to_string(data("libreoffice.txt")).expect("text");
    assert!(text.contains("\n1. The Supplier shall deliver.\n1. On time\n2. In full\n2. The Client shall pay {{fee}}.\n- bullet one\n"));
    let csv = std::fs::read_to_string(data("libreoffice.csv")).expect("csv");
    assert!(csv.starts_with("date,name,amount,flag\n2026-12-17,\"Smith, J\",1234.5,TRUE\n"));
}

#[test]
fn a_template_is_filled() {
    let dir = scratch("fill");
    let out = dir.join("filled.docx");
    let out = out.to_str().expect("path");
    let template = data("template.docx");
    let values = data("template.values");

    let listed = run("docxfill", &["--list", &template]);
    assert_eq!(
        String::from_utf8_lossy(&listed.stdout),
        "address\ndate\nfee\nother.party\nparty\nrole-2\ntitle\nunit\nunknown\n"
    );
    // A placeholder without a value: nothing is written.
    let refused = run("docxfill", &[&template, out, "--values", &values]);
    assert_eq!(refused.status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&refused.stderr)
            .contains("no value for title, unknown; nothing was written")
    );
    assert!(!std::path::Path::new(out).exists());

    let filled = run(
        "docxfill",
        &[
            &template,
            out,
            "--values",
            &values,
            "--keep-missing",
            "title=The \"Deal\"",
        ],
    );
    assert!(
        filled.status.success(),
        "{}",
        String::from_utf8_lossy(&filled.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&filled.stdout),
        "filled 14 placeholders\n"
    );
    assert_eq!(
        String::from_utf8_lossy(&filled.stderr),
        "docxfill: not in the template: unknown-key\n"
    );
    gives("docx2txt", &[out], "template.filled.txt");
    // Filling again changes nothing but the placeholder that was kept.
    let again = dir.join("again.docx");
    let again = again.to_str().expect("path");
    assert!(
        run("docxfill", &[out, again, "unknown=known"])
            .status
            .success()
    );
    let text = String::from_utf8_lossy(&run("docx2txt", &[again]).stdout).into_owned();
    assert!(text.contains("Kept: known.\n") && text.contains("Between Acme & Sons <Ltd> and"));

    // A document LibreOffice wrote, with a placeholder cut by a change of type.
    let office = run(
        "docxfill",
        &[
            &data("libreoffice.docx"),
            out,
            "client=A",
            "supplier=B",
            "date=C",
            "fee=D",
        ],
    );
    assert_eq!(
        String::from_utf8_lossy(&office.stdout),
        "filled 5 placeholders\n"
    );
    let text = String::from_utf8_lossy(&run("docx2txt", &[out]).stdout).into_owned();
    assert!(
        text.contains("Between A and B, dated C.\n")
            && text.contains("| Licence & support | D |\n")
    );
    std::fs::remove_dir_all(&dir).expect("remove");
}

#[test]
fn what_is_not_a_document_is_refused_without_a_crash() {
    let dir = scratch("damaged");
    let out = dir.join("out.docx");
    let out = out.to_str().expect("path");
    for name in ["contract.docx", "template.docx", "libreoffice.docx"] {
        let whole = std::fs::read(data(name)).expect("read");
        let mut cases: Vec<Vec<u8>> = vec![Vec::new(), b"PK\x05\x06".to_vec()];
        for cut in [22, whole.len() / 3, whole.len() - 1] {
            cases.push(whole[..cut].to_vec());
        }
        for step in [5usize, 31, 211, 1553] {
            let mut damaged = whole.clone();
            for at in (step..damaged.len()).step_by(step) {
                damaged[at] ^= 0x5a;
            }
            cases.push(damaged);
        }
        for (i, bytes) in cases.iter().enumerate() {
            let path = dir.join(format!("case{i}.docx"));
            std::fs::write(&path, bytes).expect("write");
            let path = path.to_str().expect("path");
            for (program, args) in [
                ("docx2txt", vec!["--changes", "--comments", path]),
                ("docxfill", vec!["--list", path]),
                (
                    "docxfill",
                    vec![path, out, "--keep-missing", "party=x\ny", "title=<&>"],
                ),
            ] {
                let ended = run(program, &args).status.code();
                // Ended by itself, with 0 or 1: not by a signal or a panic (101).
                assert!(
                    matches!(ended, Some(0 | 1)),
                    "{name} case {i} {program}: {ended:?}"
                );
            }
        }
    }
    // A spreadsheet is no document, and the other way round.
    assert_eq!(
        run("docx2txt", &[&data("kinds.xlsx")]).status.code(),
        Some(1)
    );
    assert_eq!(
        run("docxfill", &["--list", &data("kinds.xlsx")])
            .status
            .code(),
        Some(1)
    );
    assert_eq!(
        run("xlsx2csv", &[&data("contract.docx")]).status.code(),
        Some(1)
    );
    assert_eq!(run("docx2txt", &[]).status.code(), Some(2));
    assert_eq!(run("docxfill", &["only-one"]).status.code(), Some(2));
    assert_eq!(
        run("docxfill", &[&data("template.docx"), out, "no equals"])
            .status
            .code(),
        Some(1)
    );
    std::fs::remove_dir_all(&dir).expect("remove");
}
