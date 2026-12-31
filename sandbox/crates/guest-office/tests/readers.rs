//! Runs `xlsx2csv` and `pptx2txt` on files written here, each with
//! something the files of `tests/data` do not have.

use std::path::PathBuf;
use std::process::{Command, Output};

use guest_office::zip;

const RELS: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";

/// An archive of `parts`, as a file named `name`.
fn file(name: &str, parts: &[(&str, &str)]) -> PathBuf {
    let mut archive = zip::Writer::default();
    for (part, content) in parts {
        archive.add(part, content.as_bytes()).expect("added");
    }
    let dir = std::env::temp_dir().join(format!("guest-office-readers-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("directory");
    let path = dir.join(name);
    std::fs::write(&path, archive.finish().expect("archive")).expect("written");
    path
}

/// A workbook of one sheet with the rows `rows`, and the shared strings
/// `strings`; its sheet is the target `target` of the workbook.
fn workbook(name: &str, target: &str, strings: &str, rows: &str) -> PathBuf {
    let book = format!(
        "<workbook xmlns:r=\"{RELS}\"><sheets><sheet name=\"S\" sheetId=\"1\" r:id=\"rId1\"/></sheets></workbook>"
    );
    let links = format!(
        "<Relationships><Relationship Id=\"rId1\" Type=\"{RELS}/worksheet\" Target=\"{target}\"/></Relationships>"
    );
    let styles =
        "<styleSheet><cellXfs><xf numFmtId=\"0\"/><xf numFmtId=\"14\"/></cellXfs></styleSheet>";
    let sheet = format!("<worksheet><sheetData>{rows}</sheetData></worksheet>");
    file(
        name,
        &[
            ("xl/workbook.xml", &book),
            ("xl/_rels/workbook.xml.rels", &links),
            ("xl/styles.xml", styles),
            ("xl/sharedStrings.xml", &format!("<sst>{strings}</sst>")),
            ("xl/worksheets/sheet1.xml", &sheet),
        ],
    )
}

fn run(program: &str, path: &PathBuf) -> Output {
    Command::new(program).arg(path).output().expect("run")
}

fn csv(path: &PathBuf) -> String {
    let out = run(env!("CARGO_BIN_EXE_xlsx2csv"), path);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).expect("text")
}

#[test]
fn the_day_1900_did_not_have_is_printed_as_excel_shows_it() {
    let rows = "<row r=\"1\"><c r=\"A1\" s=\"1\"><v>59</v></c><c r=\"B1\" s=\"1\"><v>60</v></c><c r=\"C1\" s=\"1\"><v>61</v></c><c r=\"D1\" s=\"1\"><v>60.5</v></c></row>";
    assert_eq!(
        csv(&workbook("leap.xlsx", "worksheets/sheet1.xml", "", rows)),
        "1900-02-28,1900-02-29,1900-03-01,1900-02-29 12:00:00\n"
    );
}

#[test]
fn a_cell_beyond_the_last_column_is_refused() {
    let rows = "<row r=\"1\"><c r=\"XFD1\"><v>1</v></c></row>";
    let last = csv(&workbook("last.xlsx", "worksheets/sheet1.xml", "", rows));
    assert_eq!(last, format!("{}1\n", ",".repeat(16_383)));
    for reference in ["XFE1", "ZZZZZZ1", "ZZZZZZZZZZZZZZZZZZZZZZZZZZZZZZ1"] {
        let rows = format!("<row r=\"1\"><c r=\"{reference}\"><v>1</v></c></row>");
        let path = workbook("beyond.xlsx", "worksheets/sheet1.xml", "", &rows);
        let out = run(env!("CARGO_BIN_EXE_xlsx2csv"), &path);
        assert_eq!(out.status.code(), Some(1), "{reference}");
        assert!(out.stdout.is_empty());
        assert!(String::from_utf8_lossy(&out.stderr).contains("beyond the last column"));
    }
}

#[test]
fn how_an_inline_string_is_read_aloud_is_not_printed() {
    let rows = "<row r=\"1\"><c r=\"A1\" t=\"inlineStr\"><is><r><t>rich </t></r><r><rPr><b/></rPr><t>text</t></r><rPh sb=\"0\" eb=\"1\"><t>spoken</t></rPh><phoneticPr fontId=\"1\"/></is></c><c r=\"B1\" t=\"inlineStr\"><is><t>next</t></is></c></row>";
    assert_eq!(
        csv(&workbook("spoken.xlsx", "worksheets/sheet1.xml", "", rows)),
        "rich text,next\n"
    );
}

#[test]
fn comments_cdata_and_quoted_values_are_read_as_xml_has_them() {
    let strings = "<si><t>A<!-- > not this -->B</t></si><si><t><![CDATA[R&D <ACME>]]></t></si>";
    let rows = "<row r=\"1\" note=\"a>b\"><c r=\"A1\" t=\"s\"><v>0</v></c><c r=\"B1\" t=\"s\" note='>'><v>1</v></c><!-- <c r=\"C1\"><v>3</v></c> --><c r=\"D1\" t=\"inlineStr\"><is><t><![CDATA[1 < 2]]></t></is></c></row>";
    // A sheet whose target says where it is seen from.
    assert_eq!(
        csv(&workbook(
            "marks.xlsx",
            "./worksheets/sheet1.xml",
            strings,
            rows
        )),
        "AB,R&D <ACME>,,1 < 2\n"
    );
}

#[test]
fn a_presentation_in_no_folder_is_read() {
    let slide = |text: &str| {
        format!(
            "<p:sld><p:sp><p:txBody><a:p><a:r><a:t>{text}</a:t></a:r></a:p></p:txBody></p:sp></p:sld>"
        )
    };
    let path = file(
        "root.pptx",
        &[
            (
                "_rels/.rels",
                &format!(
                    "<Relationships><Relationship Id=\"rId1\" Type=\"{RELS}/officeDocument\" Target=\"presentation.xml\"/></Relationships>"
                ),
            ),
            (
                "presentation.xml",
                &format!(
                    "<p:presentation xmlns:r=\"{RELS}\"><p:sldIdLst><p:sldId id=\"256\" r:id=\"rId2\"/><p:sldId id=\"257\" r:id=\"rId3\"/></p:sldIdLst></p:presentation>"
                ),
            ),
            (
                "_rels/presentation.xml.rels",
                &format!(
                    "<Relationships><Relationship Id=\"rId2\" Type=\"{RELS}/slide\" Target=\"slides/slide1.xml\"/><Relationship Id=\"rId3\" Type=\"{RELS}/slide\" Target=\"/two.xml\"/></Relationships>"
                ),
            ),
            ("slides/slide1.xml", &slide("One")),
            ("two.xml", &slide("Two")),
            (
                "_rels/two.xml.rels",
                &format!(
                    "<Relationships><Relationship Id=\"rId1\" Type=\"{RELS}/notesSlide\" Target=\"notes.xml\"/></Relationships>"
                ),
            ),
            ("notes.xml", &slide("Said")),
        ],
    );
    let out = Command::new(env!("CARGO_BIN_EXE_pptx2txt"))
        .arg("--notes")
        .arg(&path)
        .output()
        .expect("run");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "# Slide 1\nOne\n\n# Slide 2\nTwo\nNote: Said\n"
    );
}
