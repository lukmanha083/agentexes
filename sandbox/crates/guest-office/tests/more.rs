//! `docxedit`, `pptx2txt` and the looks of `csv2xlsx`: each is run on the
//! files of `tests/data` and its result read back.

use std::path::PathBuf;
use std::process::{Command, Output};

use guest_office::zip;

fn data(name: &str) -> String {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/data")
        .join(name);
    path.to_str().expect("path").to_string()
}

fn run(program: &str, args: &[&str]) -> Output {
    let path = match program {
        "docxedit" => env!("CARGO_BIN_EXE_docxedit"),
        "md2docx" => env!("CARGO_BIN_EXE_md2docx"),
        "md2pptx" => env!("CARGO_BIN_EXE_md2pptx"),
        "docxfill" => env!("CARGO_BIN_EXE_docxfill"),
        "xlsxedit" => env!("CARGO_BIN_EXE_xlsxedit"),
        "docx2txt" => env!("CARGO_BIN_EXE_docx2txt"),
        "pptx2txt" => env!("CARGO_BIN_EXE_pptx2txt"),
        "csv2xlsx" => env!("CARGO_BIN_EXE_csv2xlsx"),
        _ => env!("CARGO_BIN_EXE_xlsx2csv"),
    };
    Command::new(path).args(args).output().expect("run")
}

fn out(program: &str, args: &[&str]) -> String {
    let done = run(program, args);
    assert!(
        done.status.success(),
        "{program}: {}",
        String::from_utf8_lossy(&done.stderr)
    );
    String::from_utf8(done.stdout).expect("text")
}

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("guest-office-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("directory");
    dir
}

fn part(file: &str, name: &str) -> Option<Vec<u8>> {
    let archive = std::fs::read(file).expect("read");
    let members = zip::members(&archive).expect("archive");
    let member = members.iter().find(|m| m.name == name.as_bytes())?;
    let bytes = member.bytes(64 << 20).expect("content");
    assert_eq!(zip::crc32(&bytes), member.checksum(), "{name}");
    Some(bytes)
}

#[test]
fn the_text_of_a_document_is_changed_and_the_rest_kept() {
    let dir = scratch("docxedit");
    let edited = dir.join("out.docx");
    let edited = edited.to_str().expect("path");
    let office = data("libreoffice.docx");
    assert!(out("docxedit", &["--list", &office]).starts_with("1\tService Agreement\n2\tBetween {{client}} and {{supplier}}, dated {{date}}.\n3\tObligations\n4\tThe Supplier shall deliver.\n"));
    // A text in one piece and one LibreOffice cut in three; a paragraph set,
    // one taken out of a list, one added to it, and the only one of a
    // table cell, which is emptied and stays.
    let done = out(
        "docxedit",
        &[
            &office,
            edited,
            "--replace",
            "shall deliver",
            "must deliver & <install>",
            "--replace",
            "{{supplier}}",
            "Béta GmbH",
            "--set",
            "5",
            "Promptly",
            "--delete",
            "6",
            "--insert-after",
            "7",
            "The Client may terminate.\nOn notice.",
            "--delete",
            "11",
        ],
    );
    assert_eq!(
        done,
        "replaced 2, set 1, deleted 1, emptied 1, inserted 1\n"
    );
    assert_eq!(
        out("docx2txt", &[edited]),
        "# Service Agreement\nBetween {{client}} and Béta GmbH, dated {{date}}.\n## Obligations\n\
         1. The Supplier must deliver & <install>.\n1. Promptly\n2. The Client shall pay {{fee}}.\n\
         3. The Client may terminate.\nOn notice.\n- bullet one\n| Item | Price |\n|  | {{fee}} |\nCafé “quoted” text.\n"
    );
    for name in [
        "word/styles.xml",
        "word/numbering.xml",
        "word/settings.xml",
        "[Content_Types].xml",
    ] {
        assert!(
            part(&office, name) == part(edited, name) && part(edited, name).is_some(),
            "{name}"
        );
    }

    // A text that is there twice, or not at all, changes nothing.
    let twice = run("docxedit", &[&office, edited, "--replace", "{{fee}}", "X"]);
    assert_eq!(twice.status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&twice.stderr)
            .contains("is in the document 2 times; nothing was written")
    );
    assert_eq!(
        out(
            "docxedit",
            &[&office, edited, "--all", "--replace", "{{fee}}", "€ 5"]
        ),
        "replaced 2, set 0, deleted 0, emptied 0, inserted 0\n"
    );
    let absent = run(
        "docxedit",
        &[&office, edited, "--replace", "Supplier shall pay", "X"],
    );
    assert!(
        String::from_utf8_lossy(&absent.stderr)
            .contains("is not in the document; nothing was written")
    );
    let beyond = run("docxedit", &[&office, edited, "--delete", "14"]);
    assert!(
        String::from_utf8_lossy(&beyond.stderr)
            .contains("there is no paragraph 14: the document has 13")
    );

    // The contract of the other tests: a clause reworded where it has
    // tracked changes, in a footnote, and a paragraph set that had no text.
    let contract = data("contract.docx");
    let listed = out("docxedit", &["--list", &contract]);
    let empty = listed
        .lines()
        .position(|l| l.ends_with('\t'))
        .expect("an empty paragraph")
        + 1;
    let done = out(
        "docxedit",
        &[
            &contract,
            edited,
            "--replace",
            "five years",
            "ten years",
            "--replace",
            "See clause 1.2",
            "See clause 1.1",
            "--set",
            &empty.to_string(),
            "now with text",
            "--set",
            "1",
            "Purchase Agreement",
        ],
    );
    assert_eq!(
        done,
        "replaced 2, set 2, deleted 0, emptied 0, inserted 0\n"
    );
    let text = out("docx2txt", &[edited]);
    assert!(
        text.starts_with("# Purchase Agreement\n# 1. Definitions\n"),
        "{text}"
    );
    assert!(
        text.contains("## 2.1 This Agreement runs for ten years.\n")
            && text.contains("[^1]:  See clause 1.1.\n")
            && text.contains("now with text")
    );
    assert_eq!(run("docxedit", &[]).status.code(), Some(2));
    assert_eq!(run("docxedit", &[&contract, edited]).status.code(), Some(2));
    assert_eq!(
        run("docxedit", &[&data("kinds.xlsx"), edited, "--delete", "1"])
            .status
            .code(),
        Some(1)
    );
    std::fs::remove_dir_all(&dir).expect("remove");
}

#[test]
fn the_text_of_a_presentation() {
    assert_eq!(
        out("pptx2txt", &[&data("deck.pptx")]),
        std::fs::read_to_string(data("deck.txt")).expect("text")
    );
    assert_eq!(
        out("pptx2txt", &["--notes", &data("deck.pptx")]),
        std::fs::read_to_string(data("deck.notes.txt")).expect("text")
    );
    // One LibreOffice 26 wrote: two slides, a list in levels, a table, notes.
    assert_eq!(
        out("pptx2txt", &["--notes", &data("libreoffice.pptx")]),
        "# Slide 1\nQuarterly review & outlook\nRevenue up 12%\n  Europe leads\nCosts flat\nNote: Mention the Café deal.\n\n\
         # Slide 2\nNumbers\n| Region | Sales |\n| EU | 1,200 |\nA free text box\n"
    );
    assert_eq!(
        run("pptx2txt", &[&data("contract.docx")]).status.code(),
        Some(1)
    );
    assert_eq!(
        run("pptx2txt", &[&data("kinds.xlsx")]).status.code(),
        Some(1)
    );
    assert_eq!(run("pptx2txt", &[]).status.code(), Some(2));
}

#[test]
fn the_looks_of_a_written_workbook() {
    let dir = scratch("looks");
    let book = dir.join("out.xlsx");
    let book = book.to_str().expect("path");
    let done = out(
        "csv2xlsx",
        &[
            "--formulas",
            book,
            "--sheet",
            "Report",
            "--merge",
            "a1:d1",
            "--style",
            "1=bold,center,fill=DDEBF7",
            "--style",
            "A2:D2=bold,border,color=#ffffff,fill=1F4E78",
            "--style",
            "C=format=#,##0.00",
            "--style",
            "D3:D99=italic,right,format=0.0%",
            "--style",
            "B=format=dd/mm/yyyy",
            "--width",
            "A=24",
            "--filter",
            &data("report.csv"),
            &data("sales.csv"),
        ],
    );
    assert_eq!(done, "wrote 10 rows in 2 sheets\n");
    // The values are what they were; a date keeps being one under a number
    // format for its column, and under a date format of the caller's.
    assert_eq!(
        out("xlsx2csv", &[book]),
        "Report for 2026\nItem,Due,Price,Share\nRent,2026-01-31,1200,0.25\nPower,2026-02-28,80.5,0.0175\nTotal,,\n"
    );
    let styles = String::from_utf8(part(book, "xl/styles.xml").expect("styles")).expect("text");
    for wanted in [
        "formatCode=\"dd/mm/yyyy\"",
        "formatCode=\"#,##0.00\"",
        "formatCode=\"0.0%\"",
        "<color rgb=\"FFFFFFFF\"/>",
        "<fgColor rgb=\"FF1F4E78\"/>",
        "<left style=\"thin\">",
        "<alignment horizontal=\"center\"/>",
        "<font><i/>",
    ] {
        assert!(styles.contains(wanted), "{wanted} in {styles}");
    }
    let sheet =
        String::from_utf8(part(book, "xl/worksheets/sheet1.xml").expect("sheet")).expect("text");
    assert!(sheet.contains("<col min=\"1\" max=\"1\" width=\"24\" customWidth=\"1\"/>"));
    assert!(sheet.ends_with("</sheetData><autoFilter ref=\"A1:D5\"/><mergeCells count=\"1\"><mergeCell ref=\"A1:D1\"/></mergeCells></worksheet>"));
    // The second sheet has none of the first sheet's looks, and its dates are dates.
    let second =
        String::from_utf8(part(book, "xl/worksheets/sheet2.xml").expect("sheet")).expect("text");
    assert!(!second.contains("mergeCell") && !second.contains("autoFilter"));
    assert!(out("xlsx2csv", &[book, "2"]).contains("\n2026-12-17,2026-12-17 08:30:00,"));

    for (bad, says) in [
        (vec!["--style", "A1=shiny"], "is no property of a cell"),
        (vec!["--style", "A1=fill=red"], "is not a colour"),
        (vec!["--style", "1A=bold"], "is not RANGE=PROPERTIES"),
        (vec!["--merge", "A:B"], "is not a range of cells"),
        (vec!["--width", "A1=3"], "is not COLUMN=WIDTH"),
    ] {
        let mut args = vec![book];
        args.extend(bad);
        let file = data("report.csv");
        args.push(&file);
        let refused = run("csv2xlsx", &args);
        assert!(
            String::from_utf8_lossy(&refused.stderr).contains(says),
            "{says}: {}",
            String::from_utf8_lossy(&refused.stderr)
        );
    }
    std::fs::remove_dir_all(&dir).expect("remove");
}

#[test]
fn damaged_documents_and_presentations_give_no_crash() {
    let dir = scratch("moredamaged");
    let (bad, edited) = (dir.join("bad"), dir.join("out"));
    let (bad_path, edited) = (bad.to_str().expect("path"), edited.to_str().expect("path"));
    for name in [
        "contract.docx",
        "libreoffice.docx",
        "template.docx",
        "deck.pptx",
        "libreoffice.pptx",
    ] {
        let whole = std::fs::read(data(name)).expect("read");
        let mut cases: Vec<Vec<u8>> = vec![
            whole[..whole.len() / 2].to_vec(),
            whole[..whole.len() - 1].to_vec(),
        ];
        for step in [5usize, 31, 211, 1553] {
            let mut damaged = whole.clone();
            for at in (step..damaged.len()).step_by(step) {
                damaged[at] ^= 0x5a;
            }
            cases.push(damaged);
        }
        for (i, bytes) in cases.iter().enumerate() {
            std::fs::write(&bad, bytes).expect("write");
            for (program, args) in [
                ("pptx2txt", vec!["--notes", bad_path]),
                ("docxedit", vec!["--list", bad_path]),
                (
                    "docxedit",
                    vec![
                        bad_path,
                        edited,
                        "--track",
                        "--date",
                        "2026-12-17",
                        "--all",
                        "--replace",
                        "e",
                        "<&>",
                        "--set",
                        "1",
                        "x",
                        "--delete",
                        "2",
                        "--insert-after",
                        "3",
                        "z",
                        "--comment",
                        "1",
                        "c",
                        "--delete-row",
                        "9",
                    ],
                ),
                (
                    "docxedit",
                    vec![
                        bad_path,
                        edited,
                        "--all",
                        "--bold",
                        "a",
                        "--italic",
                        "e",
                        "--comment",
                        "2",
                        "c",
                        "--add-row",
                        "10",
                        "a|b",
                        "--style",
                        "1",
                        "heading 1",
                    ],
                ),
                ("docxedit", vec!["--styles", bad_path]),
                (
                    "docxedit",
                    vec![
                        bad_path,
                        edited,
                        "--all",
                        "--replace",
                        "e",
                        "<&>",
                        "--set",
                        "1",
                        "x\ny",
                        "--delete",
                        "2",
                        "--insert-after",
                        "3",
                        "z",
                    ],
                ),
            ] {
                let code = run(program, &args).status.code();
                assert!(
                    matches!(code, Some(0 | 1)),
                    "{name} case {i} {program}: {code:?}"
                );
            }
        }
    }
    std::fs::remove_dir_all(&dir).expect("remove");
}

#[test]
fn the_looks_of_a_workbook_that_exists() {
    let dir = scratch("restyle");
    let (first, second) = (dir.join("one.xlsx"), dir.join("two.xlsx"));
    let (first, second) = (
        first.to_str().expect("path"),
        second.to_str().expect("path"),
    );
    // A workbook LibreOffice wrote: a bold first row, dates in B, a fill in C2.
    let budget = data("budget.xlsx");
    let run_edit = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_xlsxedit"))
            .args(args)
            .output()
            .expect("run")
    };
    let done = run_edit(&[
        &budget,
        first,
        "--style",
        "A1:F1=fill=1F4E78,color=FFFFFF,center",
        "--style",
        "B=format=#,##0.00",
        "--style",
        "A2:A4=italic,border",
        "--style",
        "H2:I3=fill=FFFF99",
        "--merge",
        "h2:i3",
        "H2=Note",
        "C3=99.5",
    ]);
    assert!(
        done.status.success(),
        "{}",
        String::from_utf8_lossy(&done.stderr)
    );
    // 6 cells of row 1, B2 and B3 (B1 is among the 6, and the sheet has no B4), 3 of A, 4 of H2:I3.
    assert_eq!(
        String::from_utf8_lossy(&done.stdout),
        "set 2 cells, added 0 rows and 0 sheets, styled 15 cells, merged 1 ranges\n"
    );
    // The values are as they were, but for the two that were set; a date
    // is a date still under a number format for its column. Row 4, which
    // the sheet did not have, is there for the look of A4.
    assert_eq!(
        out("xlsx2csv", &[first]),
        "Item,Due,Price,Qty,Total,\nRent,2026-01-31,1200,12,,,,Note,\nPower,2026-02-28,99.5,12,,,,,\n\nSum,,,,\n"
    );
    let styles = String::from_utf8(part(first, "xl/styles.xml").expect("styles")).expect("text");
    let old = String::from_utf8(part(&budget, "xl/styles.xml").expect("styles")).expect("text");
    let xfs = |text: &str| {
        text[text.find("<cellXfs").expect("styles")..text.find("</cellXfs>").expect("end")]
            .to_string()
    };
    // The styles the workbook had are there unchanged, and more follow them.
    assert!(
        xfs(&styles).starts_with(&xfs(&old).replace("count=\"5\"", "count=\"12\"")),
        "{styles}"
    );
    assert!(
        styles.contains("<fgColor rgb=\"FF1F4E78\"/>") && styles.contains("<left style=\"thin\">")
    );
    let sheet =
        String::from_utf8(part(first, "xl/worksheets/sheet1.xml").expect("sheet")).expect("text");
    // A1 was bold and is bold in the new style: its font has the colour and the <b/> of the old one.
    let style_of = |cell: &str| -> usize {
        let at = sheet.find(&format!("<c r=\"{cell}\"")).expect("cell");
        let tag = &sheet[at..at + sheet[at..].find('>').expect("tag")];
        let s = &tag[tag.find(" s=\"").expect("style") + 4..];
        s[..s.find('"').expect("quote")].parse().expect("number")
    };
    let all: Vec<&str> = xfs(&styles)
        .split("<xf ")
        .skip(1)
        .collect::<Vec<_>>()
        .into_iter()
        .map(|x| &styles[styles.find(x).expect("xf")..][..x.len()])
        .collect();
    let font_of = |style: usize| -> String {
        let xf = all[style];
        let id: usize = xf[xf.find("fontId=\"").expect("font") + 8..]
            .split('"')
            .next()
            .expect("id")
            .parse()
            .expect("number");
        let fonts =
            &styles[styles.find("<fonts").expect("fonts")..styles.find("</fonts>").expect("end")];
        fonts.split("<font>").nth(id + 1).expect("font").to_string()
    };
    assert!(
        font_of(style_of("A1")).contains("<b")
            && font_of(style_of("A1")).contains("<color rgb=\"FFFFFFFF\"/>")
    );
    assert!(!font_of(style_of("F1")).contains("<b") && font_of(style_of("A2")).contains("<i/>"));
    assert!(
        all[style_of("B2")].contains("numFmtId=\"165\""),
        "the date keeps its format"
    );
    assert!(
        all[style_of("B1")].contains("numFmtId=\"166\""),
        "a format the workbook has is used"
    );
    assert!(sheet.contains("</sheetData><mergeCells><mergeCell ref=\"H2:I3\"/></mergeCells><"));
    assert!(
        sheet.contains("<c r=\"I3\" s=\"11\"/>"),
        "a cell the sheet did not have is made for its look"
    );
    for name in [
        "xl/worksheets/sheet2.xml",
        "xl/workbook.xml",
        "docProps/app.xml",
    ] {
        if name != "xl/workbook.xml" {
            assert!(part(first, name).is_some(), "{name}");
        }
    }

    // A second change: another range beside the first, one that shares
    // cells with it refused, and a look on rows that are added.
    let refused = run_edit(&[first, second, "--merge", "I3:J4"]);
    assert_eq!(refused.status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&refused.stderr)
            .contains("I3:J4 cannot be merged: H2:I3 is merged already")
    );
    assert!(!std::path::Path::new(second).exists());
    let rows = dir.join("rows.csv");
    std::fs::write(&rows, "Water,2026-03-31,40,12\n").expect("write");
    let done = run_edit(&[
        first,
        second,
        "--merge",
        "A7:B7",
        "--rows",
        rows.to_str().expect("path"),
        "--style",
        "6=bold,wrap",
    ]);
    assert_eq!(
        String::from_utf8_lossy(&done.stdout),
        "set 0 cells, added 1 rows and 0 sheets, styled 4 cells, merged 1 ranges\n"
    );
    let sheet =
        String::from_utf8(part(second, "xl/worksheets/sheet1.xml").expect("sheet")).expect("text");
    assert!(
        sheet.contains(
            "<mergeCells><mergeCell ref=\"H2:I3\"/><mergeCell ref=\"A7:B7\"/></mergeCells>"
        )
    );
    assert!(out("xlsx2csv", &[second]).ends_with("Sum,,,,\nWater,2026-03-31,40,12\n"));
    let styles = String::from_utf8(part(second, "xl/styles.xml").expect("styles")).expect("text");
    assert!(styles.contains("wrapText=\"1\""));

    // One csv2xlsx wrote, and what is refused.
    let made = dir.join("made.xlsx");
    let made = made.to_str().expect("path");
    out("csv2xlsx", &["--header", made, &data("sales.csv")]);
    let done = run_edit(&[
        made,
        second,
        "--style",
        "A1:C1=fill=DDEBF7,border",
        "--style",
        "D=right,format=0.0%",
    ]);
    assert!(
        done.status.success(),
        "{}",
        String::from_utf8_lossy(&done.stderr)
    );
    assert_eq!(out("xlsx2csv", &[second]), out("xlsx2csv", &[made]));
    for (bad, says) in [
        (vec!["--style", "A1=shiny"], "is no property of a cell"),
        (vec!["--merge", "A1"], "is not a range of cells"),
        (
            vec!["--style", "D=format=0.0%,right"],
            "format= must be the last property",
        ),
        (vec!["--merge", "A1:B2", "--merge", "B2:C3"], "share cells"),
        (
            vec!["--style", "A1:Z9999=bold"],
            "for more than 50000 cells",
        ),
    ] {
        let mut args = vec![made, second];
        args.extend(bad);
        let refused = run_edit(&args);
        assert!(
            String::from_utf8_lossy(&refused.stderr).contains(says),
            "{says}: {}",
            String::from_utf8_lossy(&refused.stderr)
        );
    }
    // Damaged styles give an error or a file, not a crash.
    let whole = std::fs::read(&budget).expect("read");
    for step in [7usize, 97, 389, 2003] {
        let mut damaged = whole.clone();
        for at in (step..damaged.len()).step_by(step) {
            damaged[at] ^= 0x21;
        }
        std::fs::write(&rows, &damaged).expect("write");
        let code = run_edit(&[
            rows.to_str().expect("path"),
            second,
            "--style",
            "A1:C3=bold,fill=FFFF99,format=0.0",
            "--merge",
            "A9:B9",
        ])
        .status
        .code();
        assert!(matches!(code, Some(0 | 1)), "{step}: {code:?}");
    }
    std::fs::remove_dir_all(&dir).expect("remove");
}

fn stderr(done: &Output) -> String {
    String::from_utf8_lossy(&done.stderr).into_owned()
}

#[test]
fn changes_to_a_document_are_tracked_and_commented() {
    let dir = scratch("track");
    let (first, second) = (dir.join("one.docx"), dir.join("two.docx"));
    let (first, second) = (
        first.to_str().expect("path"),
        second.to_str().expect("path"),
    );
    let office = data("libreoffice.docx");
    let done = out(
        "docxedit",
        &[
            &office,
            first,
            "--track",
            "--author",
            "A. Lawyer",
            "--date",
            "2026-12-17",
            "--replace",
            "shall deliver",
            "must deliver",
            "--replace",
            "{{supplier}}",
            "Beta GmbH",
            "--set",
            "5",
            "Promptly",
            "--delete",
            "6",
            "--insert-after",
            "7",
            "The Client may terminate.",
            "--comment",
            "4",
            "Is \"must\" agreed?",
            "--add-row",
            "10",
            "Cable|€ 5",
            "--delete-row",
            "12",
        ],
    );
    assert_eq!(
        done,
        "replaced 2, set 1, deleted 1, emptied 0, inserted 1, commented 1, rows added 1, rows deleted 1, as tracked changes\n"
    );
    // As it reads when every change is accepted, and with the changes shown:
    // the old text is in the file still.
    assert_eq!(
        out("docx2txt", &[first]),
        std::fs::read_to_string(data("tracked.txt")).expect("text")
    );
    assert_eq!(
        out("docx2txt", &["--changes", "--comments", first]),
        std::fs::read_to_string(data("tracked.changes.txt")).expect("text")
    );
    let body = String::from_utf8(part(first, "word/document.xml").expect("body")).expect("text");
    assert!(body.contains("w:author=\"A. Lawyer\" w:date=\"2026-12-17T00:00:00Z\"><w:r>"));
    // The end of the deleted paragraph and the rows carry the change too.
    assert!(
        body.contains("<w:rPr><w:del w:id=")
            && body.contains("<w:ins w:id=")
            && body.contains("</w:trPr>")
    );
    assert!(part(first, "word/comments.xml").is_some());
    let types =
        String::from_utf8(part(first, "[Content_Types].xml").expect("types")).expect("text");
    let links = String::from_utf8(part(first, "word/_rels/document.xml.rels").expect("links"))
        .expect("text");
    assert!(types.contains("/word/comments.xml") && links.contains("Target=\"comments.xml\""));
    for name in ["word/styles.xml", "word/numbering.xml", "word/settings.xml"] {
        assert!(part(&office, name) == part(first, name), "{name}");
    }

    // A second round: its numbers are others than those of the first, a
    // second comment joins the first, and a text in a tracked insertion is
    // not changed with --track, but is without.
    let refused = run(
        "docxedit",
        &[first, second, "--track", "--replace", "Beta GmbH", "x"],
    );
    assert_eq!(refused.status.code(), Some(1));
    assert!(
        stderr(&refused).contains(
            "paragraph 2: a text cannot be changed here: it is in a tracked change already"
        ),
        "{}",
        stderr(&refused)
    );
    out(
        "docxedit",
        &[
            first,
            second,
            "--track",
            "--date",
            "2026-12-18",
            "--replace",
            "bullet one",
            "bullet two",
            "--comment",
            "1",
            "second",
        ],
    );
    let body = String::from_utf8(part(second, "word/document.xml").expect("body")).expect("text");
    let changes: Vec<&str> = body
        .split("<w:ins w:id=\"")
        .chain(body.split("<w:del w:id=\""))
        .filter_map(|rest| rest.split('"').next())
        .filter(|id| id.bytes().all(|b| b.is_ascii_digit()) && !id.is_empty())
        .collect();
    let mut ids = changes.clone();
    ids.sort_unstable();
    ids.dedup();
    assert!(
        changes.len() > 10 && changes.len() == ids.len(),
        "{changes:?}"
    );
    let read = out("docx2txt", &["--comments", second]);
    assert!(
        read.contains("A. Lawyer: Is \"must\" agreed?")
            && read.contains("Agent: second")
            && read.contains("- bullet two"),
        "{read}"
    );
    assert!(
        out(
            "docxedit",
            &[first, second, "--replace", "Beta GmbH", "Gamma AG"]
        )
        .starts_with("replaced 1,")
    );
    assert!(out("docx2txt", &[second]).contains("and Gamma AG, dated"));
    assert!(
        stderr(&run(
            "docxedit",
            &[
                &office,
                second,
                "--track",
                "--date",
                "17.12.2026",
                "--delete",
                "6"
            ]
        ))
        .contains("is not a date")
    );
    std::fs::remove_dir_all(&dir).expect("remove");
}

#[test]
fn type_styles_rows_and_comments_of_a_document() {
    let dir = scratch("format");
    let edited = dir.join("out.docx");
    let edited = edited.to_str().expect("path");
    let office = data("libreoffice.docx");
    // Also a paragraph added after one and the next taken out, which once
    // lost the added one.
    let done = out(
        "docxedit",
        &[
            &office,
            edited,
            "--bold",
            "Supplier shall",
            "--italic",
            "quoted",
            "--underline",
            "{{supplier}}",
            "--highlight",
            "Obligations",
            "--style",
            "13",
            "Heading 2",
            "--add-row",
            "12",
            "Cable|5",
            "--delete-row",
            "10",
            "--insert-after",
            "5",
            "new",
            "--delete",
            "6",
            "--comment",
            "1",
            "Title ok?",
            "--comment",
            "3",
            "second",
        ],
    );
    assert_eq!(
        done,
        "replaced 0, set 0, deleted 1, emptied 0, inserted 1, formatted 4, styled 1, commented 2, rows added 1, rows deleted 1\n"
    );
    assert_eq!(
        out("docx2txt", &["--comments", edited]),
        "# Service Agreement[c1]\nBetween {{client}} and {{supplier}}, dated {{date}}.\n## Obligations[c2]\n1. The Supplier shall deliver.\n\
         1. On time\n2. new\n2. The Client shall pay {{fee}}.\n- bullet one\n| Licence & support | {{fee}} |\n| Cable | 5 |\n\
         ## Café “quoted” text.\n\n[c1] Agent: Title ok?\n[c2] Agent: second\n"
    );
    let body = String::from_utf8(part(edited, "word/document.xml").expect("body")).expect("text");
    assert!(
        body.contains("<w:b/></w:rPr><w:t xml:space=\"preserve\">Supplier shall</w:t></w:r>"),
        "the words are a run of their own"
    );
    assert!(body.contains("<w:i/>") && body.contains("<w:highlight w:val=\"yellow\"/>"));
    // The placeholder LibreOffice cut in three is underlined in each piece.
    assert_eq!(body.matches("<w:u w:val=\"single\"/>").count(), 3);
    let styles = out("docxedit", &["--styles", &office]);
    assert!(
        styles.lines().any(|l| l == "heading 2") && styles.lines().any(|l| l == "Normal"),
        "{styles}"
    );

    for (bad, says) in [
        (
            vec!["--style", "1", "No Such Style"],
            "the document has no paragraph style \"No Such Style\"",
        ),
        (
            vec!["--add-row", "12", "a|b|c"],
            "has 2 cells, and 3 were given",
        ),
        (vec!["--add-row", "1", "a"], "paragraph 1 is not in a table"),
        (
            vec!["--delete-row", "10", "--delete-row", "12"],
            "the only row of its table",
        ),
        (vec!["--bold", "{{fee}}"], "is in the document 2 times"),
        (vec!["--comment", "99", "x"], "there is no paragraph 99"),
    ] {
        let mut args = vec![office.as_str(), edited];
        args.extend(bad);
        let refused = run("docxedit", &args);
        assert_eq!(refused.status.code(), Some(1));
        assert!(
            stderr(&refused).contains(says),
            "{says}: {}",
            stderr(&refused)
        );
    }
    std::fs::remove_dir_all(&dir).expect("remove");
}

#[test]
fn a_document_is_written_from_markdown() {
    let dir = scratch("md");
    let made = dir.join("memo.docx");
    let made = made.to_str().expect("path");
    assert_eq!(
        out(
            "md2docx",
            &[
                "--number-headings",
                "--page-numbers",
                &data("memo.md"),
                made
            ]
        ),
        "wrote 28 paragraphs\n"
    );
    // Read back: the headings numbered as clauses, two lists that each
    // count from 1, a list within a list, a table, a `|` in a cell.
    assert_eq!(
        out("docx2txt", &[made]),
        std::fs::read_to_string(data("memo.txt")).expect("text")
    );
    let body = String::from_utf8(part(made, "word/document.xml").expect("body")).expect("text");
    for wanted in [
        "<w:rPr><w:b/></w:rPr><w:t xml:space=\"preserve\">Acme Ltd</w:t>",
        "<w:i/></w:rPr><w:t xml:space=\"preserve\">Supplier</w:t>",
        "<w:strike/>",
        "file_name_x and 2*3*4 stay",
        "<w:br/>",
        "<w:br w:type=\"page\"/>",
        "<w:hyperlink r:id=\"rIdLink1\">",
        "let x = &lt;1 &amp; 2&gt;;",
        "<w:footerReference",
        "<w:pgSz w:w=\"11906\"",
        "<w:trPr><w:tblHeader/></w:trPr>",
    ] {
        assert!(body.contains(wanted), "{wanted}");
    }
    let links = String::from_utf8(part(made, "word/_rels/document.xml.rels").expect("links"))
        .expect("text");
    assert!(
        links.contains("Target=\"https://example.com/reg?a=1&amp;b=2\" TargetMode=\"External\"")
    );
    assert!(part(made, "word/footer1.xml").is_some());
    // What was written can be changed like any document.
    assert!(out("docxedit", &["--list", made]).contains("\t\"Term\" means five years.\n"));
    let edited = dir.join("edited.docx");
    let edited = edited.to_str().expect("path");
    out(
        "docxedit",
        &[
            made,
            edited,
            "--track",
            "--date",
            "2026-12-17",
            "--replace",
            "five years",
            "ten years",
            "--style",
            "2",
            "heading 2",
        ],
    );
    assert!(out("docx2txt", &["--changes", edited]).contains("means [-five years-]{+ten years+}."));

    // Plain, from standard input: no numbers, no footer, the other page.
    let mut child = Command::new(env!("CARGO_BIN_EXE_md2docx"))
        .args([
            "--letter",
            "--font",
            "Times New Roman",
            "--size",
            "12",
            "-",
            made,
        ])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .expect("run");
    std::io::Write::write_all(
        &mut child.stdin.take().expect("stdin"),
        "# One\n\nText with an *unclosed mark and a [broken](link\n".as_bytes(),
    )
    .expect("write");
    assert!(child.wait_with_output().expect("wait").status.success());
    assert_eq!(
        out("docx2txt", &[made]),
        "# One\nText with an *unclosed mark and a [broken](link\n"
    );
    let styles = String::from_utf8(part(made, "word/styles.xml").expect("styles")).expect("text");
    assert!(
        styles.contains("w:ascii=\"Times New Roman\"") && styles.contains("<w:sz w:val=\"24\"/>")
    );
    assert!(part(made, "word/footer1.xml").is_none());
    assert_eq!(run("md2docx", &[made]).status.code(), Some(2));
    assert_eq!(
        run("md2docx", &["--size", "500", "-", made]).status.code(),
        Some(1)
    );

    // Any bytes are text: no crash.
    let odd = dir.join("odd.md");
    let whole = std::fs::read(data("budget.xlsx")).expect("read");
    std::fs::write(
        &odd,
        [
            &whole[..],
            b"\n|a|\\|\n|-\n- x\n   1. y\n**\n`\n[](\n> \n```",
        ]
        .concat(),
    )
    .expect("write");
    assert!(
        run("md2docx", &[odd.to_str().expect("path"), made])
            .status
            .success()
    );
    assert!(run("docx2txt", &[made]).status.success());
    std::fs::remove_dir_all(&dir).expect("remove");
}

#[test]
fn rows_of_a_sheet_in_parts_and_another_name_for_a_sheet() {
    let dir = scratch("parts");
    let many = data("many.xlsx");
    let whole = out("xlsx2csv", &[&many]);
    let lines: Vec<&str> = whole.lines().collect();
    // The parts together are the whole.
    let first = out("xlsx2csv", &["--rows", "1-3000", &many]);
    let second = out("xlsx2csv", &[&many, "--rows", "3001-9999999"]);
    assert_eq!(format!("{first}{second}"), whole);
    assert_eq!(
        out("xlsx2csv", &["--rows", "1,5999-6000", &many]),
        format!("{}\n{}\n{}\n", lines[0], lines[5998], lines[5999])
    );
    assert_eq!(out("xlsx2csv", &["--rows", "7000-8000", &many]), "");
    assert!(stderr(&run("xlsx2csv", &["--rows", "5-2", &many])).contains("is not a range of rows"));

    let renamed = dir.join("out.xlsx");
    let renamed = renamed.to_str().expect("path");
    let budget = data("budget.xlsx");
    assert_eq!(
        out(
            "xlsxedit",
            &[
                &budget,
                renamed,
                "--rename-sheet",
                "Summary",
                "Über & <sicht>"
            ]
        ),
        "set 0 cells, added 0 rows and 0 sheets, renamed 1 sheets\n"
    );
    assert_eq!(
        out("xlsx2csv", &["--sheets", renamed]),
        "Budget\nÜber & <sicht>\n"
    );
    assert_eq!(
        out("xlsx2csv", &[renamed, "Über & <sicht>"]),
        out("xlsx2csv", &[renamed, "2"])
    );
    for (bad, says) in [
        (
            ["Budget", "Costs"],
            "the sheet \"Budget\" is named in xl/worksheets/sheet2.xml",
        ),
        (["Summary", "Budget"], "cannot be the name of a sheet"),
        (["Summary", "a/b"], "cannot be the name of a sheet"),
        (["Nope", "x"], "there is no sheet \"Nope\""),
    ] {
        let refused = run(
            "xlsxedit",
            &[&budget, renamed, "--rename-sheet", bad[0], bad[1]],
        );
        assert_eq!(refused.status.code(), Some(1));
        assert!(
            stderr(&refused).contains(says),
            "{says}: {}",
            stderr(&refused)
        );
    }
    std::fs::remove_dir_all(&dir).expect("remove");
}

#[test]
fn a_presentation_is_written_from_markdown() {
    let dir = scratch("slides");
    let made = dir.join("deck.pptx");
    let made = made.to_str().expect("path");
    assert_eq!(
        out("md2pptx", &[&data("slides.md"), made]),
        "wrote 6 slides\n"
    );
    // Read back: a title slide with its subtitle, levels of a list, a
    // table under a text, numbers, a slide without a title, notes.
    assert_eq!(
        out("pptx2txt", &["--notes", made]),
        std::fs::read_to_string(data("slides.txt")).expect("text")
    );
    let slide = |n: usize| {
        String::from_utf8(part(made, &format!("ppt/slides/slide{n}.xml")).expect("slide"))
            .expect("text")
    };
    assert!(
        slide(1).contains("<p:ph type=\"ctrTitle\"/>")
            && slide(1).contains("<p:ph type=\"subTitle\" idx=\"1\"/>")
    );
    assert!(
        slide(2).contains("b=\"1\" dirty=\"0\"></a:rPr><a:t>12%</a:t>")
            && slide(2).contains("<a:pPr lvl=\"2\"/>")
    );
    assert!(slide(2).contains("<a:hlinkClick r:id=\"rIdLink1\"/>"));
    let links = String::from_utf8(part(made, "ppt/slides/_rels/slide2.xml.rels").expect("links"))
        .expect("text");
    assert!(
        links.contains("Target=\"https://example.com/r?a=1&amp;b=2\" TargetMode=\"External\"")
            && links.contains("notesSlide2.xml")
    );
    assert!(
        slide(3).contains("uri=\"http://schemas.openxmlformats.org/drawingml/2006/table\"")
            && slide(3).contains("<a:tblPr firstRow=\"1\"/>")
    );
    assert!(
        slide(4).contains("<a:buAutoNum type=\"arabicPeriod\"/>")
            && slide(4).contains("strike=\"sngStrike\"")
    );
    assert!(
        slide(5).contains("let x = &lt;1 &amp; 2&gt;;") && !slide(5).contains("type=\"title\"")
    );
    assert!(
        slide(6).contains("<p:ph type=\"ctrTitle\"/>"),
        "a heading alone is a title slide"
    );
    let whole =
        String::from_utf8(part(made, "ppt/presentation.xml").expect("presentation")).expect("text");
    assert!(
        whole.contains("<p:sldSz cx=\"12192000\" cy=\"6858000\"/>")
            && whole.contains("<p:notesMasterIdLst>")
    );
    // Every part the list of parts names is there, and every part is named.
    let types = String::from_utf8(part(made, "[Content_Types].xml").expect("types")).expect("text");
    for name in types
        .split("PartName=\"/")
        .skip(1)
        .filter_map(|rest| rest.split('"').next())
    {
        assert!(part(made, name).is_some(), "{name}");
    }
    assert_eq!(types.matches("<Override").count(), 5 + 6 + 1 + 2);

    // 4:3, from standard input, without notes: no notes master.
    let mut child = Command::new(env!("CARGO_BIN_EXE_md2pptx"))
        .args(["--4x3", "-", made])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .expect("run");
    std::io::Write::write_all(
        &mut child.stdin.take().expect("stdin"),
        "No heading, only *text\n\n- and a point\n".as_bytes(),
    )
    .expect("write");
    assert!(child.wait_with_output().expect("wait").status.success());
    assert_eq!(
        out("pptx2txt", &[made]),
        "# Slide 1\nNo heading, only *text\nand a point\n"
    );
    assert!(part(made, "ppt/notesMasters/notesMaster1.xml").is_none());
    let whole =
        String::from_utf8(part(made, "ppt/presentation.xml").expect("presentation")).expect("text");
    assert!(whole.contains("<p:sldSz cx=\"9144000\""));

    let empty = dir.join("empty.md");
    std::fs::write(&empty, "\n\n").expect("write");
    let refused = run("md2pptx", &[empty.to_str().expect("path"), made]);
    assert!(stderr(&refused).contains("nothing for a slide"));
    assert_eq!(run("md2pptx", &[made]).status.code(), Some(2));
    // Any bytes are text: no crash.
    let whole = std::fs::read(data("budget.xlsx")).expect("read");
    std::fs::write(
        &empty,
        [
            &whole[..],
            b"\n# t\n|a|\\|\n|-\n- x\n   1. y\nNote:\n**\n`\n[](\n```",
        ]
        .concat(),
    )
    .expect("write");
    assert!(
        run("md2pptx", &[empty.to_str().expect("path"), made])
            .status
            .success()
    );
    assert!(run("pptx2txt", &["--notes", made]).status.success());
    std::fs::remove_dir_all(&dir).expect("remove");
}

#[test]
fn rows_and_blocks_of_a_template_are_written_for_every_item() {
    let dir = scratch("loops");
    let filled = dir.join("out.docx");
    let filled = filled.to_str().expect("path");
    // A template LibreOffice wrote: a block of two paragraphs between
    // {{#parties}} and {{/parties}}, and a row of a table with {{items.…}},
    // one of them cut by a change of type.
    let template = data("invoice.docx");
    assert_eq!(
        out("docxfill", &["--list", &template]),
        "client\ncurrency\nitems.name\nitems.price\nitems.qty\nnumber\nparties.city\nparties.name\nparties.role\ntotal\n"
    );
    let (items, parties) = (data("items.csv"), data("parties.csv"));
    let done = out(
        "docxfill",
        &[
            &template,
            filled,
            "--rows",
            "items",
            &items,
            "--rows",
            "parties",
            &parties,
            "number=2026-041",
            "client=Acme Ltd",
            "currency=EUR",
            "total=2,181.00",
        ],
    );
    assert_eq!(
        done,
        "filled 22 placeholders; wrote rows and blocks 5 times for 5 items\n"
    );
    assert_eq!(
        out("docx2txt", &[filled]),
        "# Invoice 2026-041\nTo: Acme Ltd\nParty: Acme Ltd, of London\n(the \"Client\")\nParty: Beta GmbH, of Berlin\n(the \"Supplier\")\n\
         | Item | Qty | Price |\n| Licence, annual | 1 | 1,200.00 EUR |\n| Support & <care> | 12 | 80.50 EUR |\n| Cable | 3 | 5 EUR |\n\
         | Total |  | 2,181.00 EUR |\nThank you.\n"
    );
    for name in [
        "word/styles.xml",
        "word/settings.xml",
        "[Content_Types].xml",
    ] {
        assert!(
            part(&template, name) == part(filled, name) && part(filled, name).is_some(),
            "{name}"
        );
    }

    // A list without items leaves nothing of its row or its block.
    let none = dir.join("none.csv");
    std::fs::write(&none, "name,qty,price\n").expect("write");
    let none = none.to_str().expect("path");
    out(
        "docxfill",
        &[
            &template,
            filled,
            "--rows",
            "items",
            none,
            "--rows",
            "parties",
            none,
            "--keep-missing",
        ],
    );
    assert_eq!(
        out("docx2txt", &[filled]),
        "# Invoice {{number}}\nTo: {{client}}\n| Item | Qty | Price |\n| Total |  | {{total}} {{currency}} |\nThank you.\n"
    );

    let refused = run(
        "docxfill",
        &[
            &template,
            filled,
            "--rows",
            "items",
            &parties,
            "--keep-missing",
        ],
    );
    assert!(
        stderr(&refused).contains(
            "the list items has no column \"qty\" for {{items.qty}}; it has name, city, role"
        ),
        "{}",
        stderr(&refused)
    );
    let refused = run(
        "docxfill",
        &[
            &template,
            filled,
            "--rows",
            "items",
            &items,
            "number=1",
            "client=x",
            "currency=y",
            "total=z",
        ],
    );
    assert_eq!(refused.status.code(), Some(1));
    assert!(
        stderr(&refused).contains("no value for parties.city, parties.name, parties.role")
            && stderr(&refused).contains("given with --rows parties FILE.csv"),
        "{}",
        stderr(&refused)
    );
    assert!(
        stderr(&run(
            "docxfill",
            &[&template, filled, "--rows", "a.b", &items]
        ))
        .contains("is not the name of a list")
    );
    // A placeholder of a list outside a table and outside a block, and a
    // block that is not closed: the contract of the other tests has
    // {{client}} in a paragraph, which a list named so cannot fill.
    let odd = dir.join("odd.csv");
    std::fs::write(&odd, "x\n1\n").expect("write");
    let plain = data("template.docx");
    let listed = out("docxfill", &["--list", &plain]);
    if let Some((name, _)) = listed.lines().find_map(|key| key.split_once('.')) {
        let refused = run(
            "docxfill",
            &[
                &plain,
                filled,
                "--rows",
                name,
                odd.to_str().expect("path"),
                "--keep-missing",
            ],
        );
        assert_eq!(refused.status.code(), Some(1), "{}", stderr(&refused));
    }
    // Damaged templates give an error or a file, not a crash.
    let whole = std::fs::read(&template).expect("read");
    let bad = dir.join("bad.docx");
    for step in [5usize, 31, 211, 1553] {
        let mut damaged = whole.clone();
        for at in (step..damaged.len()).step_by(step) {
            damaged[at] ^= 0x5a;
        }
        std::fs::write(&bad, &damaged).expect("write");
        let code = run(
            "docxfill",
            &[
                bad.to_str().expect("path"),
                filled,
                "--rows",
                "items",
                &items,
                "--rows",
                "parties",
                &parties,
                "--keep-missing",
            ],
        )
        .status
        .code();
        assert!(matches!(code, Some(0 | 1)), "{step}: {code:?}");
    }
    std::fs::remove_dir_all(&dir).expect("remove");
}

#[test]
fn a_sheet_is_sorted_and_a_sheet_is_deleted() {
    let dir = scratch("sort");
    let path = |name: &str| dir.join(name).to_str().expect("path").to_string();
    let (people, other, book, done) =
        (path("p.csv"), path("o.csv"), path("t.xlsx"), path("s.xlsx"));
    std::fs::write(&people, "Name,Region,Sales,Date\ncarol,EU,300,2026-03-01\nAlice,US,1200.5,2026-01-15\nbob,EU,,2026-02-01\nDave,ASIA,300,2025-12-31\n,,5,\nerin,EU,-7,2026-06-30\n").expect("write");
    std::fs::write(&other, "k,v\na,1\n").expect("write");
    out(
        "csv2xlsx",
        &[
            "--header", &book, "--sheet", "People", &people, "--sheet", "Other", &other, "--sheet",
            "Third", &other,
        ],
    );

    // Numbers the largest first, an empty cell last; equal ones by name,
    // without regard to capitals. The first row stays.
    assert_eq!(
        out(
            "xlsxedit",
            &[&book, &done, "--header", "--sort", "C:desc", "--sort", "A"]
        ),
        "set 0 cells, added 0 rows and 0 sheets, sorted 6 rows\n"
    );
    assert_eq!(
        out("xlsx2csv", &[&done]),
        "Name,Region,Sales,Date\nAlice,US,1200.5,2026-01-15\ncarol,EU,300,2026-03-01\nDave,ASIA,300,2025-12-31\n,,5\nerin,EU,-7,2026-06-30\nbob,EU,,2026-02-01\n"
    );
    // Text, then dates the latest first; the row without a region is last.
    out(
        "xlsxedit",
        &[&book, &done, "--header", "--sort", "B", "--sort", "D:desc"],
    );
    assert_eq!(
        out("xlsx2csv", &[&done]),
        "Name,Region,Sales,Date\nDave,ASIA,300,2025-12-31\nerin,EU,-7,2026-06-30\ncarol,EU,300,2026-03-01\nbob,EU,,2026-02-01\nAlice,US,1200.5,2026-01-15\n,,5\n"
    );
    // The header's look stays on the first row, and the other sheets are as they were.
    assert_eq!(out("xlsx2csv", &[&done, "Other"]), "k,v\na,1\n");
    let sheet =
        String::from_utf8(part(&done, "xl/worksheets/sheet1.xml").expect("sheet")).expect("text");
    assert!(
        sheet.contains("<c r=\"A2\"")
            && sheet.contains("<c r=\"C7\"")
            && !sheet.contains("r=\"A7\"")
            && !sheet.contains("r=\"A8\"")
    );

    // A sheet LibreOffice wrote, with shared strings, a filter and its name in the workbook.
    let three = data("three.xlsx");
    assert_eq!(
        out(
            "xlsxedit",
            &[
                &three, &done, "--sheet", "Data", "--header", "--sort", "B:desc", "--sort", "A"
            ]
        ),
        "set 0 cells, added 0 rows and 0 sheets, sorted 3 rows\n"
    );
    assert_eq!(
        out("xlsx2csv", &[&done, "Data"]),
        "Name,Qty\nApple,10\nfig,3\npear,3\n"
    );

    // Refused: formulas, a sheet another names, other changes in the same command.
    let refused = run("xlsxedit", &[&data("budget.xlsx"), &done, "--sort", "A"]);
    assert!(
        stderr(&refused).contains("which sorting its rows would make wrong"),
        "{}",
        stderr(&refused)
    );
    let refused = run(
        "xlsxedit",
        &[
            &data("budget.xlsx"),
            &done,
            "--sheet",
            "Summary",
            "--sort",
            "A",
        ],
    );
    assert!(
        stderr(&refused).contains("the sheet has formulas"),
        "{}",
        stderr(&refused)
    );
    assert!(
        stderr(&run("xlsxedit", &[&book, &done, "--sort", "A", "B2=1"]))
            .contains("a command of its own")
    );
    assert!(
        stderr(&run("xlsxedit", &[&book, &done, "--sort", "7"]))
            .contains("is not a column to sort by")
    );
    let merged = path("m.xlsx");
    out("xlsxedit", &[&book, &merged, "--merge", "A9:B9"]);
    assert!(stderr(&run("xlsxedit", &[&merged, &done, "--sort", "A"])).contains("merged cells"));

    // A sheet is taken out, with a new one added in the same command.
    assert_eq!(
        out(
            "xlsxedit",
            &[
                &book,
                &done,
                "--delete-sheet",
                "Other",
                "--add-sheet",
                "New",
                &other
            ]
        ),
        "set 0 cells, added 0 rows and 1 sheets, deleted 1 sheets\n"
    );
    assert_eq!(
        out("xlsx2csv", &["--sheets", &done]),
        "People\nThird\nNew\n"
    );
    assert!(part(&done, "xl/worksheets/sheet2.xml").is_none());
    assert_eq!(out("xlsx2csv", &[&done, "Third"]), "k,v\na,1\n");
    let types =
        String::from_utf8(part(&done, "[Content_Types].xml").expect("types")).expect("text");
    assert!(!types.contains("sheet2.xml"));
    // In LibreOffice's workbook the names that belong to a sheet follow it:
    // the area to print goes with its sheet, the filter is of the second sheet now.
    out("xlsxedit", &[&three, &done, "--delete-sheet", "Print me"]);
    let workbook =
        String::from_utf8(part(&done, "xl/workbook.xml").expect("workbook")).expect("text");
    assert!(
        !workbook.contains("Print_Area")
            && workbook.contains("localSheetId=\"1\" name=\"_xlnm._FilterDatabase\""),
        "{workbook}"
    );
    assert_eq!(out("xlsx2csv", &["--sheets", &done]), "Notes\nData\n");
    assert_eq!(
        out("xlsx2csv", &[&done, "Data"]),
        "Name,Qty\npear,3\nApple,10\nfig,3\n"
    );
    out("xlsxedit", &[&three, &done, "--delete-sheet", "1"]);
    let workbook =
        String::from_utf8(part(&done, "xl/workbook.xml").expect("workbook")).expect("text");
    assert!(
        workbook.contains("localSheetId=\"0\" name=\"_xlnm.Print_Area\"")
            && workbook.contains("localSheetId=\"1\" name=\"_xlnm._FilterDatabase\"")
    );

    // Refused: the last sheet, a sheet a formula names, one with a drawing, one that is changed.
    let refused = run(
        "xlsxedit",
        &[
            &book,
            &done,
            "--delete-sheet",
            "People",
            "--delete-sheet",
            "2",
            "--delete-sheet",
            "Third",
        ],
    );
    assert!(
        stderr(&refused).contains("the last one stays"),
        "{}",
        stderr(&refused)
    );
    let refused = run(
        "xlsxedit",
        &[&data("budget.xlsx"), &done, "--delete-sheet", "Budget"],
    );
    assert!(
        stderr(&refused).contains("is named in xl/worksheets/sheet2.xml")
            && stderr(&refused).contains("it stays"),
        "{}",
        stderr(&refused)
    );
    // A drawing with nothing in it goes with its sheet.
    assert_eq!(
        out("xlsxedit", &[&three, &done, "--delete-sheet", "Data"]),
        "set 0 cells, added 0 rows and 0 sheets, deleted 1 sheets\n"
    );
    assert!(
        stderr(&run(
            "xlsxedit",
            &[&book, &done, "--delete-sheet", "People", "A1=3"]
        ))
        .contains("to be changed and deleted")
    );
    assert!(
        stderr(&run("xlsxedit", &[&book, &done, "--delete-sheet", "Nope"]))
            .contains("there is no sheet")
    );

    // Damaged workbooks give an error or a file, not a crash.
    let whole = std::fs::read(&three).expect("read");
    let bad = path("bad.xlsx");
    for step in [7usize, 41, 311, 1777] {
        let mut damaged = whole.clone();
        for at in (step..damaged.len()).step_by(step) {
            damaged[at] ^= 0x5a;
        }
        std::fs::write(&bad, &damaged).expect("write");
        for args in [
            vec!["--sheet", "3", "--sort", "A"],
            vec!["--delete-sheet", "1"],
        ] {
            let code = run(
                "xlsxedit",
                &[&[bad.as_str(), done.as_str()][..], &args[..]].concat(),
            )
            .status
            .code();
            assert!(matches!(code, Some(0 | 1)), "{step}: {code:?}");
        }
    }
    std::fs::remove_dir_all(&dir).expect("remove");
}

#[test]
fn tracked_changes_are_accepted_or_rejected_and_words_get_a_comment() {
    let dir = scratch("resolve");
    let path = |name: &str| dir.join(name).to_str().expect("path").to_string();
    let (tracked, done) = (path("tracked.docx"), path("done.docx"));
    let original = data("libreoffice.docx");
    out(
        "docxedit",
        &[
            &original,
            &tracked,
            "--track",
            "--author",
            "A. Lawyer",
            "--date",
            "2026-12-17",
            "--replace",
            "shall deliver",
            "must deliver",
            "--replace",
            "{{supplier}}",
            "Beta GmbH",
            "--set",
            "5",
            "Promptly",
            "--delete",
            "6",
            "--insert-after",
            "7",
            "The Client may terminate.",
            "--comment",
            "4",
            "Is \"must\" agreed?",
            "--add-row",
            "10",
            "Cable|€ 5",
            "--delete-row",
            "12",
        ],
    );
    let accepted_text = std::fs::read_to_string(data("tracked.txt")).expect("text");
    assert_eq!(out("docx2txt", &[&tracked]), accepted_text);

    // Accepted: the text is what it read as, and no change is left.
    assert_eq!(
        out("docxedit", &[&tracked, &done, "--accept-all"]),
        "accepted 16 tracked changes\n"
    );
    assert_eq!(out("docx2txt", &["--changes", &done]), accepted_text);
    let body = String::from_utf8(part(&done, "word/document.xml").expect("body")).expect("text");
    for mark in ["<w:ins ", "<w:del ", "w:delText"] {
        assert!(!body.contains(mark), "{mark}");
    }
    // The comment stays, and so do the parts that were not touched.
    assert!(
        out("docx2txt", &["--comments", &done]).contains("[c1] A. Lawyer: Is \"must\" agreed?")
    );
    assert!(part(&done, "word/styles.xml") == part(&tracked, "word/styles.xml"));
    assert_eq!(
        out("docxedit", &[&done, &path("again.docx"), "--accept-all"]),
        "accepted 0 tracked changes\n"
    );

    // Rejected: the document reads as before the changes, paragraph numbers and rows too.
    assert_eq!(
        out("docxedit", &[&tracked, &done, "--reject-all"]),
        "rejected 16 tracked changes\n"
    );
    assert_eq!(
        out("docx2txt", &["--changes", &done]),
        out("docx2txt", &[&original])
    );
    assert_eq!(
        out("docxedit", &["--list", &done]),
        out("docxedit", &["--list", &original])
    );

    // A document with a moved text, an inserted end of a paragraph and a
    // change of formatting: accepted, it reads as it read; rejected, the
    // change of formatting is left and said.
    let contract = data("contract.docx");
    assert_eq!(
        out("docxedit", &[&contract, &done, "--accept-all"]),
        "accepted 6 tracked changes\n"
    );
    assert_eq!(
        out("docx2txt", &["--changes", &done]),
        out("docx2txt", &[&contract])
    );
    assert_eq!(
        out("docxedit", &[&contract, &done, "--reject-all"]),
        "rejected 5 tracked changes; 1 changes of formatting are left as tracked changes\n"
    );
    let rejected = out("docx2txt", &["--changes", &done]);
    assert!(
        rejected.contains("The Buyer shall pay within 30 days of invoice.a bullet")
            && !rejected.contains("{+"),
        "{rejected}"
    );

    // A comment on some words, also on words in a tracked change, with --track.
    assert_eq!(
        out(
            "docxedit",
            &[
                &tracked,
                &done,
                "--track",
                "--author",
                "Rev",
                "--comment-on",
                "Beta GmbH",
                "Check the name",
                "--comment-on",
                "Client shall pay",
                "When?"
            ]
        ),
        "replaced 0, set 0, deleted 0, emptied 0, inserted 0, commented 2, as tracked changes\n"
    );
    let read = out("docx2txt", &["--comments", &done]);
    assert!(
        read.contains("and Beta GmbH[c18], dated")
            && read.contains("The Client shall pay[c19] {{fee}}."),
        "{read}"
    );
    assert!(
        read.contains("[c18] Rev: Check the name")
            && read.contains("[c19] Rev: When?")
            && read.contains("[c1] A. Lawyer")
    );
    let body = String::from_utf8(part(&done, "word/document.xml").expect("body")).expect("text");
    assert!(
        body.contains("<w:commentRangeStart w:id=\"19\"/>")
            && body.contains("Client shall pay</w:t></w:r><w:commentRangeEnd w:id=\"19\"/>"),
        "{body}"
    );
    // The text without the comments is the same.
    assert_eq!(out("docx2txt", &[&done]), accepted_text);

    let refused = run(
        "docxedit",
        &[&original, &done, "--comment-on", "The", "x", "--all"],
    );
    assert!(
        stderr(&refused).contains("a comment is on one place"),
        "{}",
        stderr(&refused)
    );
    assert!(
        stderr(&run(
            "docxedit",
            &[&original, &done, "--comment-on", "not there", "x"]
        ))
        .contains("is not in the document")
    );
    assert!(
        stderr(&run(
            "docxedit",
            &[&tracked, &done, "--accept-all", "--bold", "x"]
        ))
        .contains("a command of its own")
    );
    assert!(
        stderr(&run(
            "docxedit",
            &[&tracked, &done, "--accept-all", "--reject-all"]
        ))
        .contains("one of the two")
    );

    // Damaged documents give an error or a file, not a crash.
    let whole = std::fs::read(&tracked).expect("read");
    let bad = path("bad.docx");
    for step in [5usize, 31, 211, 1553] {
        let mut damaged = whole.clone();
        for at in (step..damaged.len()).step_by(step) {
            damaged[at] ^= 0x5a;
        }
        std::fs::write(&bad, &damaged).expect("write");
        for args in [
            vec!["--accept-all"],
            vec!["--reject-all"],
            vec!["--comment-on", "Beta", "x"],
        ] {
            let code = run(
                "docxedit",
                &[&[bad.as_str(), done.as_str()][..], &args[..]].concat(),
            )
            .status
            .code();
            assert!(matches!(code, Some(0 | 1)), "{step}: {code:?}");
        }
    }
    std::fs::remove_dir_all(&dir).expect("remove");
}

/// The paragraph of `body` that holds `text`.
fn paragraph_with<'a>(body: &'a str, text: &str) -> &'a str {
    let at = body.find(text).expect("the text");
    let from = body[..at]
        .rfind("<w:p>")
        .max(body[..at].rfind("<w:p "))
        .expect("a paragraph");
    let to = at + body[at..].find("</w:p>").expect("its end");
    &body[from..to]
}

/// The properties of that paragraph.
fn properties_with<'a>(body: &'a str, text: &str) -> &'a str {
    let paragraph = paragraph_with(body, text);
    &paragraph[..paragraph.find("</w:pPr>").unwrap_or(0)]
}

#[test]
fn tracked_paragraphs_are_marked_so_that_word_keeps_their_neighbours() {
    // Word gives two paragraphs that become one the properties of the
    // first (seen in Word for the web, 17 December 2026). A paragraph is
    // therefore taken out by the end of the one before it, and added by the
    // end of the one it follows; marked otherwise, accepting the deletion of
    // a list item made the next clause an item of the lower list, and
    // rejecting an added clause made the bullet after it a clause.
    let dir = scratch("neighbours");
    let path = |name: &str| dir.join(name).to_str().expect("path").to_string();
    let (tracked, done) = (path("tracked.docx"), path("done.docx"));
    let original = data("libreoffice.docx");
    out(
        "docxedit",
        &[
            &original,
            &tracked,
            "--track",
            "--delete",
            "6",
            "--insert-after",
            "7",
            "First new.",
            "--insert-after",
            "7",
            "Second new.",
        ],
    );
    let body = String::from_utf8(part(&tracked, "word/document.xml").expect("body")).expect("text");
    // Paragraph 5 is before the one that goes; 6 keeps its own end.
    assert!(
        properties_with(&body, ">On time<").contains("<w:rPr><w:del w:id="),
        "{}",
        properties_with(&body, ">On time<")
    );
    assert!(!properties_with(&body, ">In full<").contains("<w:del "));
    assert!(paragraph_with(&body, ">In full<").contains("<w:delText"));
    // Paragraph 7 is before the first that is added, which is before the
    // second, which has the end paragraph 7 had.
    assert!(properties_with(&body, ">The Client shall pay {{fee}}.<").contains("<w:ins w:id="));
    assert!(properties_with(&body, ">First new.<").contains("<w:ins w:id="));
    let last = properties_with(&body, ">Second new.<");
    assert!(
        !last.contains("<w:ins ") && !last.contains("<w:del "),
        "{last}"
    );

    // Accepted, the clause after the deleted item is a clause still, and
    // rejected, the bullet after the added clauses is a bullet: each has
    // the list and the level it had.
    let before =
        String::from_utf8(part(&original, "word/document.xml").expect("body")).expect("text");
    let numbering = |body: &str, text: &str| {
        let properties = properties_with(body, text);
        let from = properties.find("<w:numPr>").expect("a list");
        properties[from..from + properties[from..].find("</w:numPr>").expect("its end")].to_string()
    };
    out("docxedit", &[&tracked, &done, "--accept-all"]);
    let accepted =
        String::from_utf8(part(&done, "word/document.xml").expect("body")).expect("text");
    assert_eq!(
        numbering(&accepted, ">The Client shall pay {{fee}}.<"),
        numbering(&before, ">The Client shall pay {{fee}}.<")
    );
    assert_eq!(
        numbering(&accepted, ">On time<"),
        numbering(&before, ">On time<")
    );
    assert!(!accepted.contains("In full"));
    assert_eq!(out("docx2txt", &[&done]), out("docx2txt", &[&tracked]));
    out("docxedit", &[&tracked, &done, "--reject-all"]);
    let rejected =
        String::from_utf8(part(&done, "word/document.xml").expect("body")).expect("text");
    assert_eq!(
        numbering(&rejected, ">bullet one<"),
        numbering(&before, ">bullet one<")
    );
    assert_eq!(
        numbering(&rejected, ">In full<"),
        numbering(&before, ">In full<")
    );
    assert_eq!(
        out("docx2txt", &["--changes", &done]),
        out("docx2txt", &[&original])
    );

    // A paragraph that follows none cannot be joined to one before it: it
    // is emptied, and said to be.
    assert_eq!(
        out(
            "docxedit",
            &[&original, &tracked, "--track", "--delete", "1"]
        ),
        "replaced 0, set 0, deleted 0, emptied 1, inserted 0, as tracked changes\n"
    );
    // A document Word could have written, with the end of a paragraph
    // deleted and its text kept: read as accepted, the two are one line,
    // which is what the first was.
    let joined = out("docx2txt", &[&tracked]);
    assert_eq!(
        joined.lines().count(),
        out("docx2txt", &[&original]).lines().count()
    );
    std::fs::remove_dir_all(&dir).expect("remove");
}
