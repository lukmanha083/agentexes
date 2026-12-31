//! Runs `xlsxedit`, `xlsxcalc` and `csv2xlsx` on workbooks made here, of
//! kinds no file of `tests/data` is: elements with a prefix, array
//! formulas, ranges of sheets, dates counted from 1904.

use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use guest_office::xml::{attribute, next_tag};
use guest_office::zip;

const MAIN: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
const RELATIONSHIPS: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("guest-office-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("directory");
    dir
}

fn run(program: &str, args: &[&str]) -> Output {
    Command::new(program).args(args).output().expect("run")
}

fn edit(args: &[&str]) -> Output {
    run(env!("CARGO_BIN_EXE_xlsxedit"), args)
}

fn calc(args: &[&str]) -> Output {
    run(env!("CARGO_BIN_EXE_xlsxcalc"), args)
}

fn said(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

fn part(file: &str, name: &str) -> Option<String> {
    let archive = std::fs::read(file).expect("read");
    let members = zip::members(&archive).expect("archive");
    let member = members.iter().find(|m| m.name == name.as_bytes())?;
    let bytes = member.bytes(64 << 20).expect("content");
    assert_eq!(zip::crc32(&bytes), member.checksum(), "{name}");
    Some(String::from_utf8(bytes).expect("text"))
}

/// A workbook in `dir`: `before` and `after` stand before and after the
/// list of its sheets, each of which is a name and its part; `more` are
/// other members.
fn workbook(
    dir: &Path,
    file: &str,
    (before, after): (&str, &str),
    sheets: &[(&str, &str)],
    more: &[(&str, &str)],
) -> String {
    let mut archive = zip::Writer::default();
    let (mut list, mut relations, mut types) = (String::new(), String::new(), String::new());
    for (n, (name, _)) in sheets.iter().enumerate() {
        let n = n + 1;
        list.push_str(&format!(
            "<sheet name=\"{name}\" sheetId=\"{n}\" r:id=\"rId{n}\"/>"
        ));
        relations.push_str(&format!(
            "<Relationship Id=\"rId{n}\" Type=\"{RELATIONSHIPS}/worksheet\" Target=\"worksheets/sheet{n}.xml\"/>"
        ));
        types.push_str(&format!(
            "<Override PartName=\"/xl/worksheets/sheet{n}.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml\"/>"
        ));
    }
    let mut add = |name: &str, text: &str| archive.add(name, text.as_bytes()).expect("member");
    add(
        "[Content_Types].xml",
        &format!(
            "<Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\"><Default Extension=\"rels\" ContentType=\"application/vnd.openxmlformats-package.relationships+xml\"/><Default Extension=\"xml\" ContentType=\"application/xml\"/><Override PartName=\"/xl/workbook.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml\"/>{types}</Types>"
        ),
    );
    add(
        "_rels/.rels",
        &format!(
            "<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\"><Relationship Id=\"rId1\" Type=\"{RELATIONSHIPS}/officeDocument\" Target=\"xl/workbook.xml\"/></Relationships>"
        ),
    );
    if !more.iter().any(|(name, _)| *name == "xl/workbook.xml") {
        add(
            "xl/workbook.xml",
            &format!(
                "<workbook xmlns=\"{MAIN}\" xmlns:r=\"{RELATIONSHIPS}\">{before}<sheets>{list}</sheets>{after}</workbook>"
            ),
        );
    }
    if !more
        .iter()
        .any(|(name, _)| *name == "xl/_rels/workbook.xml.rels")
    {
        add(
            "xl/_rels/workbook.xml.rels",
            &format!(
                "<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">{relations}</Relationships>"
            ),
        );
    }
    for (n, (_, sheet)) in sheets.iter().enumerate() {
        add(&format!("xl/worksheets/sheet{}.xml", n + 1), sheet);
    }
    for (name, text) in more {
        add(name, text);
    }
    let path = dir.join(file);
    std::fs::write(&path, archive.finish().expect("archive")).expect("write");
    path.to_str().expect("path").to_string()
}

/// A sheet with the cells `cells` (what stands inside each `<c>`) in column A.
fn column(cells: &[&str]) -> String {
    let mut rows = String::new();
    for (n, cell) in cells.iter().enumerate() {
        let n = n + 1;
        rows.push_str(&format!("<row r=\"{n}\"><c r=\"A{n}\">{cell}</c></row>"));
    }
    format!("<worksheet xmlns=\"{MAIN}\"><sheetData>{rows}</sheetData></worksheet>")
}

/// A sheet with a formula in each cell of column A.
fn formulas(all: &[&str]) -> String {
    let cells: Vec<String> = all
        .iter()
        .map(|formula| {
            let formula = formula.replace('&', "&amp;").replace('<', "&lt;");
            format!("<f>{formula}</f>")
        })
        .collect();
    column(&cells.iter().map(String::as_str).collect::<Vec<_>>())
}

/// The value the cell `name` of a sheet's part has, if it has one.
fn value(sheet: &str, name: &str) -> Option<String> {
    let sheet = sheet.as_bytes();
    let (mut at, mut inside, mut from) = (0, false, None);
    while let Some(tag) = next_tag(sheet, at) {
        at = tag.to;
        match (tag.name, tag.closing) {
            (b"c", false) => {
                inside = attribute(tag.attributes, b"r") == Some(name.as_bytes()) && !tag.empty;
            }
            (b"c", true) => inside = false,
            (b"v", false) if inside => from = Some(tag.to),
            (b"v", true) if inside => {
                return Some(String::from_utf8_lossy(&sheet[from?..tag.from]).into_owned());
            }
            _ => {}
        }
    }
    None
}

/// What `xlsxcalc` computes for the formulas `all`, each in a cell of
/// column A: the values, and what the program said.
fn computed(
    name: &str,
    before: &str,
    all: &[&str],
    args: &[&str],
) -> (Vec<Option<String>>, String) {
    let dir = scratch(name);
    let book = workbook(&dir, "in.xlsx", (before, ""), &[("S", &formulas(all))], &[]);
    let out = dir.join("out.xlsx");
    let out = out.to_str().expect("path");
    let mut line = vec![book.as_str(), out];
    line.extend_from_slice(args);
    let done = calc(&line);
    assert!(done.status.success(), "{}", said(&done));
    let sheet = part(out, "xl/worksheets/sheet1.xml").expect("sheet");
    let values = (1..=all.len())
        .map(|n| value(&sheet, &format!("A{n}")))
        .collect();
    std::fs::remove_dir_all(&dir).expect("remove");
    (values, String::from_utf8_lossy(&done.stdout).into_owned())
}

fn some(text: &str) -> Option<String> {
    Some(text.to_string())
}

#[test]
fn a_median_a_long_text_and_a_date_in_a_text_are_excels_or_nothing() {
    let (values, report) = computed(
        "functions",
        "",
        &[
            "MEDIAN(9E307,9E307)",
            "MEDIAN(1,3)",
            "LEN(_xlfn.CONCAT(REPT(\"a\",32767),\"b\"))",
            "LEN(_xlfn.TEXTJOIN(\"\",TRUE,REPT(\"a\",32767),\"b\"))",
            "LEN(CONCATENATE(REPT(\"a\",32767),\"b\"))",
            "LEN(SUBSTITUTE(REPT(\"a\",32767),\"a\",\"bb\"))",
            "LEN(REPT(\"\u{e9}\",20000))",
            "LEN(REPT(\"\u{e9}\",40000))",
            "DATEVALUE(\"-1\")",
            "DATEVALUE(\"1e-5\")",
            "DATEVALUE(\"2026-03-01\")",
            "LEN(_xlfn.CONCAT(REPT(\"a\",32766),\"b\"))",
        ],
        &[],
    );
    assert_eq!(
        values,
        [
            some("9e307"),
            some("2"),
            some("#VALUE!"),
            some("#VALUE!"),
            None,
            None,
            some("20000"),
            some("#VALUE!"),
            None,
            None,
            some("46082"),
            some("32767"),
        ],
        "{report}"
    );
    assert!(
        report.contains("a text of more than 32,767 characters") && report.contains("DATEVALUE"),
        "{report}"
    );
}

#[test]
fn the_last_day_is_that_of_the_calendar_when_days_count_from_1904() {
    let from_1904 = "<workbookPr date1904=\"1\"/>";
    let all = [
        "YEAR(2957003)",
        "YEAR(2957004)",
        "DATE(9999,12,31)",
        "DATE(9999,12,32)",
        "DATEVALUE(\"2026-03-01\")",
        "DATEVALUE(\"1903-06-01\")",
        "YEAR(0)",
    ];
    let (values, report) = computed("from-1904", from_1904, &all, &[]);
    assert_eq!(
        values,
        [
            some("9999"),
            some("#NUM!"),
            some("2957003"),
            some("#NUM!"),
            some("44620"),
            None,
            some("1904"),
        ],
        "{report}"
    );
    // Without it the same numbers are days of the year 9995.
    let (values, _) = computed("from-1900", "", &all[..4], &[]);
    assert_eq!(
        values,
        [some("9995"), some("9995"), some("2958465"), some("#NUM!")]
    );
    // LibreOffice's bounds are days of the calendar too.
    let (values, report) = computed(
        "from-1904-libre",
        from_1904,
        &[
            "YEAR(2957003)",
            "YEAR(2957005)",
            "DATE(9999,12,31)",
            "DATE(9999,12,40)",
        ],
        &["--as", "libreoffice"],
    );
    assert_eq!(
        values,
        [some("9999"), None, some("2957003"), None],
        "{report}"
    );
}

#[test]
fn formulas_are_computed_on_load_whatever_the_workbook_said() {
    let dir = scratch("on-load");
    let out = dir.join("out.xlsx");
    let out = out.to_str().expect("path");
    for (had, wanted) in [
        (
            "<calcPr calcId=\"191029\" fullCalcOnLoad=\"0\"/>",
            "<calcPr calcId=\"191029\" fullCalcOnLoad=\"1\"/>",
        ),
        (
            "<calcPr fullCalcOnLoad = 'false' calcId='1'/>",
            "<calcPr fullCalcOnLoad = '1' calcId='1'/>",
        ),
        (
            "<calcPr fullCalcOnLoad=\"true\"/>",
            "<calcPr fullCalcOnLoad=\"true\"/>",
        ),
        (
            "<calcPr calcId=\"1\"/>",
            "<calcPr fullCalcOnLoad=\"1\" calcId=\"1\"/>",
        ),
        ("<calcPr/>", "<calcPr fullCalcOnLoad=\"1\"/>"),
        ("", "<calcPr fullCalcOnLoad=\"1\"/>"),
    ] {
        // A formula `xlsxcalc` leaves without a value, and a number.
        let sheet = column(&["<f>NOSUCH(1)</f><v>3</v>", "<v>1</v>"]);
        // The extensions of a view are not the workbook's: what the
        // workbook says of its formulas stands after them all the same.
        let views =
            "<bookViews><workbookView><extLst><ext uri=\"x\"/></extLst></workbookView></bookViews>";
        for before in ["", views] {
            let book = workbook(&dir, "in.xlsx", (before, had), &[("S", &sheet)], &[]);
            let done = calc(&[&book, out]);
            assert!(done.status.success(), "{}", said(&done));
            let written = part(out, "xl/workbook.xml").expect("workbook");
            assert!(written.contains(wanted), "xlsxcalc, {had}: {written}");
            assert_eq!(written.matches("fullCalcOnLoad").count(), 1, "{written}");
            assert_eq!(written.matches("<calcPr").count(), 1, "{written}");
            let done = edit(&[&book, out, "A2=5"]);
            assert!(done.status.success(), "{}", said(&done));
            let written = part(out, "xl/workbook.xml").expect("workbook");
            assert!(written.contains(wanted), "xlsxedit, {had}: {written}");
            assert_eq!(written.matches("fullCalcOnLoad").count(), 1, "{written}");
            assert_eq!(written.matches("<calcPr").count(), 1, "{written}");
            // One that is made stands at the workbook's end, not in a view.
            if had.is_empty() {
                assert!(
                    written.ends_with("</sheets><calcPr fullCalcOnLoad=\"1\"/></workbook>"),
                    "{written}"
                );
            }
        }
    }
    std::fs::remove_dir_all(&dir).expect("remove");
}

#[test]
fn output_that_cannot_be_written_is_an_error_not_a_crash() {
    // A device that takes nothing: every write to it fails.
    let Ok(full) = std::fs::OpenOptions::new().write(true).open("/dev/full") else {
        return;
    };
    let dir = scratch("full");
    let out = dir.join("out.xlsx");
    let out = out.to_str().expect("path");
    let sheet = column(&["<f>NOSUCH(1)</f><v>3</v>", "<f>1+1</f><v>3</v>"]);
    let book = workbook(&dir, "in.xlsx", ("", ""), &[("S", &sheet)], &[]);
    for (program, args) in [
        (env!("CARGO_BIN_EXE_xlsxcalc"), vec![book.as_str(), out]),
        (env!("CARGO_BIN_EXE_xlsxcalc"), vec!["--check", &book]),
        (
            env!("CARGO_BIN_EXE_xlsxedit"),
            vec![book.as_str(), out, "A2=5"],
        ),
    ] {
        let done = Command::new(program)
            .args(&args)
            .stdout(Stdio::from(full.try_clone().expect("clone")))
            .output()
            .expect("run");
        assert_eq!(done.status.code(), Some(1), "{args:?}: {}", said(&done));
        assert!(!said(&done).contains("panicked"), "{}", said(&done));
    }
    std::fs::remove_dir_all(&dir).expect("remove");
}

#[test]
fn a_prefix_outside_the_cells_or_in_a_sheet_left_alone_refuses_nothing() {
    let dir = scratch("control");
    let out = dir.join("out.xlsx");
    let path = out.to_str().expect("path");
    // The place of a control has a row and a column of the drawings' names.
    let control = format!(
        "<worksheet xmlns=\"{MAIN}\" xmlns:xdr=\"http://schemas.openxmlformats.org/drawingml/2006/spreadsheetDrawing\"><sheetData><row r=\"1\"><c r=\"A1\"><v>1</v></c></row></sheetData><controls><control shapeId=\"1\" name=\"c\"><controlPr><anchor><from><xdr:col>1</xdr:col><xdr:row>1</xdr:row></from></anchor></controlPr></control></controls></worksheet>"
    );
    let book = workbook(&dir, "control.xlsx", ("", ""), &[("Form", &control)], &[]);
    let done = edit(&[&book, path, "B2=7"]);
    assert!(done.status.success(), "{}", said(&done));
    let written = part(path, "xl/worksheets/sheet1.xml").expect("sheet");
    assert!(
        written.contains("<xdr:row>1</xdr:row>") && written.contains("r=\"B2\""),
        "{written}"
    );

    // An attribute that ends like another is not taken for it.
    assert_eq!(
        guest_office::xml::attribute(b" custom:id=\"note\" id=\"7\"", b"id"),
        Some(&b"7"[..])
    );
    assert_eq!(
        guest_office::xml::attribute(b" r:id=\"rId7\"", b"id"),
        Some(&b"rId7"[..])
    );

    // A sheet is added to a workbook whose first sheet has a prefix.
    let sheet = format!(
        "<c:worksheet xmlns:c=\"{MAIN}\"><c:sheetData><c:row r=\"1\"><c:c r=\"A1\"><c:v>1</c:v></c:c></c:row></c:sheetData></c:worksheet>"
    );
    let book = workbook(
        &dir,
        "prefixed.xlsx",
        ("", ""),
        &[("Prefixed", &sheet)],
        &[],
    );
    let rows = dir.join("rows.csv");
    std::fs::write(&rows, "a,b\n1,2\n").expect("write");
    std::fs::remove_file(&out).expect("remove");
    let done = edit(&[
        &book,
        path,
        "--add-sheet",
        "New",
        rows.to_str().expect("path"),
    ]);
    assert!(done.status.success(), "{}", said(&done));
    assert_eq!(
        part(path, "xl/worksheets/sheet1.xml").expect("sheet"),
        sheet
    );
}

#[test]
fn a_sheet_or_styles_with_a_prefix_are_not_written_into() {
    let dir = scratch("prefix");
    let out = dir.join("out.xlsx");
    let sheet = format!(
        "<c:worksheet xmlns:c=\"{MAIN}\"><c:sheetData><c:row r=\"1\"><c:c r=\"A1\"><c:v>1</c:v></c:c><c:c r=\"B1\"><c:f>A1*2</c:f><c:v>2</c:v></c:c></c:row><c:row r=\"2\"/></c:sheetData></c:worksheet>"
    );
    let plain = column(&["<v>1</v>"]);
    let book = workbook(
        &dir,
        "in.xlsx",
        ("", ""),
        &[("Prefixed", &sheet), ("Plain", &plain)],
        &[],
    );
    for cell in ["A1=5", "A1=", "A2=5", "C7=5"] {
        let done = edit(&[&book, out.to_str().expect("path"), cell]);
        assert_eq!(done.status.code(), Some(1), "{cell}");
        assert!(said(&done).contains("prefix"), "{}", said(&done));
        assert!(!out.exists(), "{cell}");
    }
    // Another sheet is changed, and this one loses its results as it is written.
    let done = edit(&[
        &book,
        out.to_str().expect("path"),
        "--sheet",
        "Plain",
        "A1=5",
    ]);
    assert!(done.status.success(), "{}", said(&done));
    let written = part(out.to_str().expect("path"), "xl/worksheets/sheet1.xml").expect("sheet");
    assert_eq!(written, sheet.replace("<c:v>2</c:v>", ""));

    // Styles with a prefix: a date is text then, and a look is refused.
    let styles = format!(
        "<x:styleSheet xmlns:x=\"{MAIN}\"><x:cellXfs count=\"1\"><x:xf numFmtId=\"0\"/></x:cellXfs></x:styleSheet>"
    );
    let book = workbook(
        &dir,
        "styled.xlsx",
        ("", ""),
        &[("Plain", &plain)],
        &[("xl/styles.xml", &styles)],
    );
    std::fs::remove_file(&out).expect("remove");
    let done = edit(&[&book, out.to_str().expect("path"), "--style", "A1=bold"]);
    assert_eq!(done.status.code(), Some(1));
    assert!(said(&done).contains("prefix"), "{}", said(&done));
    assert!(!out.exists());
    let done = edit(&[&book, out.to_str().expect("path"), "A2=2026-12-17"]);
    assert!(done.status.success(), "{}", said(&done));
    let out = out.to_str().expect("path");
    assert_eq!(part(out, "xl/styles.xml").expect("styles"), styles);
    let written = part(out, "xl/worksheets/sheet1.xml").expect("sheet");
    assert!(written.contains("<t>2026-12-17</t>"), "{written}");
    std::fs::remove_dir_all(&dir).expect("remove");
}

#[test]
fn the_cells_an_array_formula_fills_lose_their_results_and_are_not_written_over() {
    let dir = scratch("arrays");
    let out = dir.join("out.xlsx");
    let sheet = format!(
        "<worksheet xmlns=\"{MAIN}\"><sheetData>\
         <row r=\"1\"><c r=\"A1\"><f t=\"array\" ref=\"A1:A3\">B1:B3*2</f><v>2</v></c><c r=\"B1\"><v>1</v></c><c r=\"C1\"><f t=\"array\" ref=\"C1\">SUM(B1:B3)</f><v>6</v></c></row>\
         <row r=\"2\"><c r=\"A2\"><v>4</v></c><c r=\"B2\"><v>2</v></c></row>\
         <row r=\"3\"><c r=\"A3\"><v>6</v></c><c r=\"B3\"><v>3</v></c></row>\
         <row r=\"4\"><c r=\"A4\"><v>8</v></c></row>\
         </sheetData></worksheet>"
    );
    let other = column(&[
        "<f t=\"array\" ref=\"A1:A2\">S!B1:B2</f><v>1</v>",
        "<v>2</v>",
        "<v>9</v>",
    ]);
    let book = workbook(
        &dir,
        "in.xlsx",
        ("", ""),
        &[("S", &sheet), ("T", &other)],
        &[],
    );
    for (cell, word) in [
        ("A1=5", "other cells take their formula"),
        ("A2=5", "A2 is a cell of the array formula of A1:A3"),
        ("A3=", "A3 is a cell of the array formula of A1:A3"),
    ] {
        let done = edit(&[&book, out.to_str().expect("path"), "B4=1", cell]);
        assert_eq!(done.status.code(), Some(1), "{cell}");
        assert!(said(&done).contains(word), "{cell}: {}", said(&done));
        assert!(!out.exists(), "{cell}");
    }
    let out = out.to_str().expect("path");
    // An array formula of one cell is a formula like another.
    let done = edit(&[&book, out, "B1=10", "C1=7"]);
    assert!(done.status.success(), "{}", said(&done));
    let written = part(out, "xl/worksheets/sheet1.xml").expect("sheet");
    for cell in ["A1", "A2", "A3"] {
        assert_eq!(value(&written, cell), None, "{cell}: {written}");
    }
    assert!(written.contains("<f t=\"array\" ref=\"A1:A3\">B1:B3*2</f>"));
    for (cell, held) in [("B1", "10"), ("B2", "2"), ("A4", "8"), ("C1", "7")] {
        assert_eq!(value(&written, cell), some(held), "{cell}: {written}");
    }
    // On the other sheets too.
    let written = part(out, "xl/worksheets/sheet2.xml").expect("sheet");
    assert_eq!(
        [
            value(&written, "A1"),
            value(&written, "A2"),
            value(&written, "A3")
        ],
        [None, None, some("9")],
        "{written}"
    );
    // With the old results kept, nothing is taken out.
    let done = edit(&[&book, out, "B1=10", "--keep-results"]);
    assert!(done.status.success(), "{}", said(&done));
    let written = part(out, "xl/worksheets/sheet1.xml").expect("sheet");
    assert_eq!(value(&written, "A2"), some("4"));
    std::fs::remove_dir_all(&dir).expect("remove");
}

#[test]
fn a_sheet_named_with_an_apostrophe_or_inside_a_range_of_sheets_is_found() {
    let dir = scratch("named");
    let out = dir.join("out.xlsx");
    let data = column(&["<v>2</v>", "<v>1</v>"]);
    let names = ["Bob's", "Jan", "Feb", "Mar", "Sum"];
    let book = |formula: &str| {
        let sum = formulas(&[formula]);
        let sheets: Vec<(&str, &str)> = names
            .iter()
            .map(|name| (*name, if *name == "Sum" { &sum[..] } else { &data[..] }))
            .collect();
        workbook(&dir, "in.xlsx", ("", ""), &sheets, &[])
    };
    let tried = |book: &str, args: &[&str]| {
        let _ = std::fs::remove_file(&out);
        let mut line = vec![book, out.to_str().expect("path")];
        line.extend_from_slice(args);
        let done = edit(&line);
        assert_eq!(done.status.success(), out.exists(), "{}", said(&done));
        (done.status.success(), said(&done))
    };
    // The name as a formula writes it between apostrophes.
    for formula in [
        "'Bob''s'!A1",
        "'bob&apos;&apos;s'!A1+1",
        "SUM('Bob''s:Jan'!A1)",
    ] {
        let book = if formula.contains("&apos;") {
            // As a program may write it into the part.
            let sum = column(&[&format!("<f>{formula}</f>")]);
            let sheets: Vec<(&str, &str)> = names
                .iter()
                .map(|name| (*name, if *name == "Sum" { &sum[..] } else { &data[..] }))
                .collect();
            workbook(&dir, "in.xlsx", ("", ""), &sheets, &[])
        } else {
            book(formula)
        };
        for args in [
            &["--rename-sheet", "Bob's", "Bob"][..],
            &["--delete-sheet", "Bob's"],
            &["--sheet", "Bob's", "--sort", "A"],
        ] {
            let (done, said) = tried(&book, args);
            assert!(
                !done && said.contains("is named in"),
                "{formula} {args:?}: {said}"
            );
        }
        let (done, said) = tried(&book, &["--rename-sheet", "Mar", "March"]);
        assert!(done, "{formula}: {said}");
    }
    // A range of sheets names its ends, and for a sheet that goes or is
    // put in another order those between them.
    for formula in ["SUM(Jan:Mar!A1)", "SUM('Jan:Mar'!A1:A2)", "SUM(mar:jan!A1)"] {
        let book = book(formula);
        for args in [
            &["--rename-sheet", "Jan", "January"][..],
            &["--rename-sheet", "Mar", "March"],
            &["--delete-sheet", "Jan"],
            &["--delete-sheet", "Feb"],
            &["--delete-sheet", "Mar"],
            &["--sheet", "Jan", "--sort", "A"],
            &["--sheet", "Feb", "--sort", "A"],
        ] {
            let (done, said) = tried(&book, args);
            assert!(
                !done && said.contains("is named in"),
                "{formula} {args:?}: {said}"
            );
        }
        for args in [
            &["--rename-sheet", "Feb", "February"][..],
            &["--rename-sheet", "Bob's", "Bob"],
            &["--delete-sheet", "Bob's"],
            &["--sheet", "Bob's", "--sort", "A"],
        ] {
            let (done, said) = tried(&book, args);
            assert!(done, "{formula} {args:?}: {said}");
        }
    }
    // A named range through sheets keeps the one between them too.
    let named = "<definedNames><definedName name=\"all\">Jan:Mar!$A$1</definedName></definedNames>";
    let sheets: Vec<(&str, &str)> = names.iter().map(|name| (*name, &data[..])).collect();
    let book = workbook(&dir, "named.xlsx", ("", named), &sheets, &[]);
    for args in [
        &["--delete-sheet", "Feb"][..],
        &["--sheet", "Feb", "--sort", "A"],
        &["--rename-sheet", "Jan", "January"],
    ] {
        let (done, said) = tried(&book, args);
        assert!(!done && said.contains("named"), "{args:?}: {said}");
    }
    let (done, said) = tried(&book, &["--delete-sheet", "Bob's"]);
    assert!(done, "{said}");
    std::fs::remove_dir_all(&dir).expect("remove");
}

#[test]
fn a_new_sheet_has_an_id_no_sheet_and_no_relationship_has() {
    let dir = scratch("ids");
    let out = dir.join("out.xlsx");
    let out = out.to_str().expect("path");
    let data = column(&["<v>1</v>"]);
    // As after a sheet this program added was stored by another under a
    // lower number, with its ids kept.
    let workbook_part = format!(
        "<workbook xmlns=\"{MAIN}\" xmlns:r=\"{RELATIONSHIPS}\"><sheets><sheet name=\"One\" sheetId=\"1\" r:id=\"rId1\"/><sheet name=\"Two\" sheetId=\"10003\" r:id=\"rIdAdded3\"/></sheets></workbook>"
    );
    let relations = format!(
        "<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\"><Relationship Id=\"rId1\" Type=\"{RELATIONSHIPS}/worksheet\" Target=\"worksheets/sheet1.xml\"/><Relationship Id='rIdAdded3' Type=\"{RELATIONSHIPS}/worksheet\" Target=\"worksheets/sheet2.xml\"/></Relationships>"
    );
    let book = workbook(
        &dir,
        "in.xlsx",
        ("", ""),
        &[("One", &data), ("Two", &data)],
        &[
            ("xl/workbook.xml", &workbook_part),
            ("xl/_rels/workbook.xml.rels", &relations),
        ],
    );
    let rows = dir.join("rows.csv");
    std::fs::write(&rows, "a,b\n1,2\n").expect("write");
    let rows = rows.to_str().expect("path");
    let done = edit(&[
        &book,
        out,
        "--add-sheet",
        "Three",
        rows,
        "--add-sheet",
        "Four",
        rows,
    ]);
    assert!(done.status.success(), "{}", said(&done));
    let written = part(out, "xl/workbook.xml").expect("workbook");
    assert!(
        written.contains("<sheet name=\"Three\" sheetId=\"10004\" r:id=\"rIdAdded1003\"/>")
            && written.contains("<sheet name=\"Four\" sheetId=\"10005\" r:id=\"rIdAdded4\"/>"),
        "{written}"
    );
    let relations = part(out, "xl/_rels/workbook.xml.rels").expect("relationships");
    assert!(
        relations.contains("Id=\"rIdAdded1003\"")
            && relations.contains("Target=\"worksheets/sheet1003.xml\"")
            && relations.matches("rIdAdded3").count() == 1,
        "{relations}"
    );
    let listed = run(env!("CARGO_BIN_EXE_xlsx2csv"), &[out, "Three"]);
    assert_eq!(String::from_utf8_lossy(&listed.stdout), "a,b\n1,2\n");

    // Above the largest id a sheet may have there is none: the first that is free.
    let workbook_part = workbook_part.replace("10003", "65534");
    let book = workbook(
        &dir,
        "most.xlsx",
        ("", ""),
        &[("One", &data), ("Two", &data)],
        &[("xl/workbook.xml", &workbook_part)],
    );
    let done = edit(&[&book, out, "--add-sheet", "Three", rows]);
    assert!(done.status.success(), "{}", said(&done));
    let written = part(out, "xl/workbook.xml").expect("workbook");
    assert!(
        written.contains("<sheet name=\"Three\" sheetId=\"2\""),
        "{written}"
    );
    std::fs::remove_dir_all(&dir).expect("remove");
}

#[test]
fn a_sheet_is_named_before_its_file() {
    let dir = scratch("csv-sheet");
    let out = dir.join("out.xlsx");
    let rows = dir.join("rows.csv");
    std::fs::write(&rows, "a,=\u{e9}\n1e309,2\n").expect("write");
    let (out, rows) = (out.to_str().expect("path"), rows.to_str().expect("path"));
    let write = env!("CARGO_BIN_EXE_csv2xlsx");
    let done = run(write, &[out, rows, "--sheet", "Report"]);
    assert_eq!(done.status.code(), Some(2), "{}", said(&done));
    assert!(!Path::new(out).exists());
    let done = run(write, &["--formulas", out, "--sheet", " 'Report' ", rows]);
    assert!(done.status.success(), "{}", said(&done));
    let written = part(out, "xl/workbook.xml").expect("workbook");
    assert!(written.contains("<sheet name=\"Report\""), "{written}");
    // A number no sheet holds is text.
    let sheet = part(out, "xl/worksheets/sheet1.xml").expect("sheet");
    assert!(
        sheet.contains("<t>1e309</t>") && sheet.contains("<v>2</v>"),
        "{sheet}"
    );
    std::fs::remove_dir_all(&dir).expect("remove");
}

#[test]
fn a_date_stays_a_date_under_styles_that_cannot_be_added_to() {
    let dir = scratch("dates");
    let out = dir.join("out.xlsx");
    let out = out.to_str().expect("path");
    let sheet = format!(
        "<worksheet xmlns=\"{MAIN}\"><sheetData><row r=\"1\"><c r=\"A1\" s=\"1\"><v>46027</v></c><c r=\"B1\"><v>1</v></c></row></sheetData></worksheet>"
    );
    let xfs = "cellXfs count=\"2\"><{0}xf numFmtId=\"0\"/><{0}xf numFmtId=\"14\" applyNumberFormat=\"1\"/></{0}cellXfs";
    for (prefix, declared) in [("", "xmlns"), ("x:", "xmlns:x")] {
        let styles = format!(
            "<{prefix}styleSheet {declared}=\"{MAIN}\"><{prefix}{}></{prefix}styleSheet>",
            xfs.replace("{0}", prefix)
        );
        let book = workbook(
            &dir,
            "in.xlsx",
            ("", ""),
            &[("S", &sheet)],
            &[("xl/styles.xml", &styles)],
        );
        // In the cell that shows dates the date is a number, as it was;
        // in the other it is text, since no style can be made for it.
        let done = edit(&[&book, out, "A1=2026-03-07", "B1=2026-03-07"]);
        assert!(done.status.success(), "{}", said(&done));
        let written = part(out, "xl/worksheets/sheet1.xml").expect("sheet");
        assert!(
            written.contains("<c r=\"A1\" s=\"1\"><v>46088</v></c>"),
            "{prefix}: {written}"
        );
        if !prefix.is_empty() {
            assert!(
                written.contains("<c r=\"B1\" t=\"inlineStr\"><is><t>2026-03-07</t></is></c>"),
                "{written}"
            );
        }
    }
    std::fs::remove_dir_all(&dir).expect("remove");
}

#[test]
fn a_new_sheet_is_named_in_a_package_that_writes_a_prefix() {
    let dir = scratch("package-prefix");
    let out = dir.join("out.xlsx");
    let out = out.to_str().expect("path");
    let data = column(&["<v>1</v>"]);
    let package = "http://schemas.openxmlformats.org/package/2006/relationships";
    let relations = format!(
        "<p:Relationships xmlns:p=\"{package}\"><p:Relationship Id=\"rId1\" Type=\"{RELATIONSHIPS}/worksheet\" Target=\"worksheets/sheet1.xml\"/></p:Relationships>"
    );
    let book = workbook(
        &dir,
        "in.xlsx",
        ("", ""),
        &[("One", &data)],
        &[("xl/_rels/workbook.xml.rels", &relations)],
    );
    let rows = dir.join("rows.csv");
    std::fs::write(&rows, "a,b\n1,2\n").expect("write");
    let done = edit(&[
        &book,
        out,
        "--add-sheet",
        "Two",
        rows.to_str().expect("path"),
    ]);
    assert!(done.status.success(), "{}", said(&done));
    let written = part(out, "xl/_rels/workbook.xml.rels").expect("relationships");
    // Under the part's prefix, or it is an element of no namespace.
    assert!(
        written.contains("<p:Relationship Id=\"rIdAdded"),
        "{written}"
    );
    assert!(!written.contains("<Relationship "), "{written}");
    // And the sheet is read through it.
    let read = run(env!("CARGO_BIN_EXE_xlsx2csv"), &[out, "Two"]);
    assert_eq!(
        String::from_utf8_lossy(&read.stdout),
        "a,b\n1,2\n",
        "{}",
        said(&read)
    );
    std::fs::remove_dir_all(&dir).expect("remove");
}

#[test]
fn the_order_to_compute_has_the_prefix_of_the_workbook_and_stands_in_no_comment() {
    let dir = scratch("order");
    let out = dir.join("out.xlsx");
    let out = out.to_str().expect("path");
    let sheet = column(&["<v>1</v>"]);
    let list = "sheets><{0}sheet name=\"S\" sheetId=\"1\" r:id=\"rId1\"/></{0}sheets";
    for (prefix, declared) in [("", "xmlns"), ("x:", "xmlns:x")] {
        let part_in = format!(
            "<!-- <extLst> </workbook> --><{prefix}workbook {declared}=\"{MAIN}\" xmlns:r=\"{RELATIONSHIPS}\"><{prefix}{}><{prefix}extLst><{prefix}ext uri=\"x\"><calcPr/></{prefix}ext></{prefix}extLst></{prefix}workbook>",
            list.replace("{0}", prefix)
        );
        let book = workbook(
            &dir,
            "in.xlsx",
            ("", ""),
            &[("S", &sheet)],
            &[("xl/workbook.xml", &part_in)],
        );
        let done = edit(&[&book, out, "A2=5"]);
        assert!(done.status.success(), "{}", said(&done));
        let written = part(out, "xl/workbook.xml").expect("workbook");
        assert!(
            written.contains(&format!(
                "</{prefix}sheets><{prefix}calcPr fullCalcOnLoad=\"1\"/><{prefix}extLst>"
            )),
            "{written}"
        );
        assert!(
            written.starts_with("<!-- <extLst> </workbook> --><"),
            "{written}"
        );
        assert!(written.contains("<calcPr/>"), "{written}");
    }
    std::fs::remove_dir_all(&dir).expect("remove");
}

#[test]
fn a_date_is_text_in_a_workbook_that_counts_from_1904() {
    let dir = scratch("from1904");
    let out = dir.join("out.xlsx");
    let out = out.to_str().expect("path");
    let styles = format!(
        "<styleSheet xmlns=\"{MAIN}\"><fonts count=\"1\"><font/></fonts><fills count=\"1\"><fill/></fills><borders count=\"1\"><border/></borders><cellStyleXfs count=\"1\"><xf/></cellStyleXfs><cellXfs count=\"2\"><xf numFmtId=\"0\"/><xf numFmtId=\"14\" applyNumberFormat=\"1\"/></cellXfs></styleSheet>"
    );
    let book_part = format!(
        "<workbook xmlns=\"{MAIN}\" xmlns:r=\"{RELATIONSHIPS}\"><workbookPr date1904=\"1\"/><sheets><sheet name=\"S\" sheetId=\"1\" r:id=\"rId1\"/></sheets></workbook>"
    );
    let sheet = &format!(
        "<worksheet xmlns=\"{MAIN}\"><sheetData><row r=\"1\"><c r=\"A1\" s=\"1\"><v>1</v></c></row></sheetData></worksheet>"
    );
    let book = workbook(
        &dir,
        "in.xlsx",
        ("", ""),
        &[("S", sheet)],
        &[("xl/styles.xml", &styles), ("xl/workbook.xml", &book_part)],
    );
    let done = edit(&[&book, out, "A1=2026-03-07", "B1=2026-03-07"]);
    assert!(done.status.success(), "{}", said(&done));
    let written = part(out, "xl/worksheets/sheet1.xml").expect("sheet");
    assert!(!written.contains("46088"), "{written}");
    assert_eq!(written.matches("<t>2026-03-07</t>").count(), 2, "{written}");
    // A child that declares a prefix of its own: the order to compute is
    // written as the root is, where that prefix is not known yet.
    let book_part = format!(
        "<workbook xmlns=\"{MAIN}\" xmlns:r=\"{RELATIONSHIPS}\"><sheets><sheet name=\"S\" sheetId=\"1\" r:id=\"rId1\"/></sheets><p:extLst xmlns:p=\"{MAIN}\"/></workbook>"
    );
    let book = workbook(
        &dir,
        "local.xlsx",
        ("", ""),
        &[("S", sheet)],
        &[("xl/workbook.xml", &book_part)],
    );
    let done = edit(&[&book, out, "A2=5"]);
    assert!(done.status.success(), "{}", said(&done));
    let written = part(out, "xl/workbook.xml").expect("workbook");
    assert!(
        written.contains("</sheets><calcPr fullCalcOnLoad=\"1\"/><p:extLst"),
        "{written}"
    );
    std::fs::remove_dir_all(&dir).expect("remove");
}
