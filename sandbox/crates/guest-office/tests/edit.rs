//! Runs `xlsxedit` and reads what it wrote back with `xlsx2csv` and with
//! the library. `budget.xlsx` was written by LibreOffice 26: two sheets,
//! formulas within and across them, bold, a number format and a date format.

use std::path::PathBuf;
use std::process::{Command, Output};

use guest_office::zip;

fn data(name: &str) -> String {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/data")
        .join(name);
    path.to_str().expect("path").to_string()
}

fn edit(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_xlsxedit"))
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

fn part(archive: &[u8], name: &str) -> Option<Vec<u8>> {
    let members = zip::members(archive).expect("archive");
    let member = members.iter().find(|m| m.name == name.as_bytes())?;
    let bytes = member.bytes(64 << 20).expect("content");
    assert_eq!(zip::crc32(&bytes), member.checksum(), "{name}");
    Some(bytes)
}

#[test]
fn cells_a_column_rows_and_a_sheet_in_a_workbook_of_libreoffice() {
    let dir = scratch("edit");
    let file = |name: &str, content: &str| {
        let path = dir.join(name);
        std::fs::write(&path, content).expect("write");
        path.to_str().expect("path").to_string()
    };
    let out = file("out.xlsx", "");
    let column = file("col.txt", "Note\nfixed\nvaries\n");
    let rows = file("rows.csv", "Water,2026-03-31,30,12,=C6*D6\n");
    let extra = file("extra.csv", "k,v\nrate,0.2\n");
    let values = file("values.txt", "A4=Phone\nC4=25\r\nD4=12\n\nC2=9999\n");
    let before = read(&[&data("budget.xlsx")]);
    assert_eq!(
        before,
        "Item,Due,Price,Qty,Total\nRent,2026-01-31,1200,12,14400\nPower,2026-02-28,80.5,12,966\nSum,,,,15366\n"
    );

    let done = edit(&[
        &data("budget.xlsx"),
        &out,
        "--formulas",
        "--values",
        &values,
        "C2=1300",
        "A3=Power & gas",
        "B3=2026-03-15",
        "E4==C4*D4",
        "--column",
        "F",
        &column,
        "--rows",
        &rows,
        "--add-sheet",
        "Rates",
        &extra,
    ]);
    assert_eq!(String::from_utf8_lossy(&done.stderr), "");
    assert_eq!(
        String::from_utf8_lossy(&done.stdout),
        "set 10 cells, added 1 rows and 1 sheets\n"
    );
    // The later value for C2 counts; the date keeps the cell's date format;
    // formulas have no result until a spreadsheet program opens the file.
    assert_eq!(
        read(&[&out]),
        "Item,Due,Price,Qty,Total,Note\nRent,2026-01-31,1300,12,,fixed\nPower & gas,2026-03-15,80.5,12,,varies\n\
         Phone,,25,12,\nSum,,,,\nWater,2026-03-31,30,12,\n"
    );
    assert_eq!(read(&["--sheets", &out]), "Budget\nSummary\nRates\n");
    assert_eq!(read(&[&out, "Summary"]), "Yearly,\nMonthly,\n");
    assert_eq!(read(&[&out, "Rates"]), "k,v\nrate,0.2\n");

    // What was not changed is in the file as it was, byte for byte.
    let (old, new) = (
        std::fs::read(data("budget.xlsx")).expect("read"),
        std::fs::read(&out).expect("read"),
    );
    for name in [
        "xl/theme/theme1.xml",
        "xl/sharedStrings.xml",
        "docProps/core.xml",
        "docProps/app.xml",
        "_rels/.rels",
    ] {
        assert!(
            part(&old, name) == part(&new, name) && part(&new, name).is_some(),
            "{name}"
        );
    }
    let sheet =
        String::from_utf8(part(&new, "xl/worksheets/sheet1.xml").expect("sheet")).expect("text");
    // The cell written over kept its style, and its formula is whole.
    assert!(
        sheet.contains("<c r=\"C2\" s=\"3\"><v>1300</v></c>") && sheet.contains(">C2*D2</f></c>")
    );
    let workbook =
        String::from_utf8(part(&new, "xl/workbook.xml").expect("workbook")).expect("text");
    assert!(
        workbook.contains("fullCalcOnLoad=\"1\"") && workbook.contains("<sheet name=\"Rates\"")
    );

    // With the old results kept, they are still there, and stale.
    assert!(
        edit(&[
            &data("budget.xlsx"),
            &out,
            "--keep-results",
            "--sheet",
            "Summary",
            "A1=Per year"
        ])
        .status
        .success()
    );
    assert_eq!(read(&[&out, "2"]), "Per year,15366\nMonthly,1280.5\n");
    assert_eq!(read(&[&out]), before);
    // Without --formulas a value that begins with = is text.
    assert!(
        edit(&[&data("budget.xlsx"), &out, "A2==1+1", "E5="])
            .status
            .success()
    );
    assert_eq!(
        read(&[&out]).lines().nth(1),
        Some("=1+1,2026-01-31,1200,12,")
    );
    std::fs::remove_dir_all(&dir).expect("remove");
}

#[test]
fn parts_are_kept_the_chain_is_taken_out_and_odd_rows_are_read() {
    let dir = scratch("parts");
    let out = dir.join("out.xlsx");
    let out = out.to_str().expect("path");
    assert_eq!(read(&[&data("parts.xlsx")]), "1,2,3\n10,20,30\n\n,x1\n");
    // Into a row without cells, a row the sheet does not have, a row
    // without references, and below everything.
    let done = edit(&[
        &data("parts.xlsx"),
        out,
        "B1=5",
        "A3=three",
        "D4=four",
        "A5=2026-12-17",
        "C9=nine",
        "A2=",
    ]);
    assert!(
        done.status.success(),
        "{}",
        String::from_utf8_lossy(&done.stderr)
    );
    assert_eq!(
        read(&[out]),
        "1,5,\n,20,\nthree\n,,,four\n2026-12-17,\n,,nine\n"
    );
    let (old, new) = (
        std::fs::read(data("parts.xlsx")).expect("read"),
        std::fs::read(out).expect("read"),
    );
    for name in ["xl/charts/chart1.xml", "xl/media/image1.png"] {
        assert!(
            part(&old, name) == part(&new, name) && part(&new, name).is_some(),
            "{name}"
        );
    }
    assert!(part(&new, "xl/calcChain.xml").is_none());
    for name in ["xl/_rels/workbook.xml.rels", "[Content_Types].xml"] {
        let text = String::from_utf8(part(&new, name).expect(name)).expect("text");
        assert!(
            !text.contains("calcChain")
                && text.contains("chart") == (name == "[Content_Types].xml"),
            "{text}"
        );
    }
    let workbook =
        String::from_utf8(part(&new, "xl/workbook.xml").expect("workbook")).expect("text");
    assert!(
        workbook.contains("<calcPr fullCalcOnLoad=\"1\" calcId=\"191029\"/>"),
        "{workbook}"
    );
    let sheet =
        String::from_utf8(part(&new, "xl/worksheets/sheet1.xml").expect("sheet")).expect("text");
    assert!(
        sheet.contains("<mergeCell ref=\"A7:B7\"/>") && !sheet.contains("<dimension"),
        "{sheet}"
    );

    // A cell other cells take their formula from is not written over.
    let refused = edit(&[&data("parts.xlsx"), out, "C1=0"]);
    assert_eq!(refused.status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&refused.stderr)
            .contains("C1: other cells take their formula from this one")
    );
    assert_eq!(
        edit(&[&data("parts.xlsx"), out, "--sheet", "Nope", "A1=1"])
            .status
            .code(),
        Some(1)
    );
    assert_eq!(
        edit(&[&data("parts.xlsx"), out, "A0=1"]).status.code(),
        Some(1)
    );
    assert_eq!(
        edit(&[&data("parts.xlsx"), out, "XFE1=1"]).status.code(),
        Some(1)
    );
    assert_eq!(edit(&[&data("parts.xlsx"), out]).status.code(), Some(2));
    assert_eq!(
        edit(&[&data("contract.docx"), out, "A1=1"]).status.code(),
        Some(1)
    );
    std::fs::remove_dir_all(&dir).expect("remove");
}

#[test]
fn a_damaged_workbook_gives_an_error_or_a_file_not_a_crash() {
    let dir = scratch("editdamaged");
    let (bad, out, rows) = (
        dir.join("bad.xlsx"),
        dir.join("out.xlsx"),
        dir.join("rows.csv"),
    );
    std::fs::write(&rows, "a,b\n1,2\n").expect("write");
    let (bad_path, out, rows) = (
        bad.to_str().expect("path"),
        out.to_str().expect("path"),
        rows.to_str().expect("path"),
    );
    for name in [
        "budget.xlsx",
        "parts.xlsx",
        "kinds.xlsx",
        "libreoffice.xlsx",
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
        cases.push(whole);
        for (i, bytes) in cases.iter().enumerate() {
            std::fs::write(&bad, bytes).expect("write");
            let ended = edit(&[
                bad_path,
                out,
                "--formulas",
                "A1==B2",
                "C3=x",
                "ZZ99=1",
                "--rows",
                rows,
                "--add-sheet",
                "New",
                rows,
            ]);
            let code = ended.status.code();
            assert!(matches!(code, Some(0 | 1)), "{name} case {i}: {code:?}");
        }
    }
    std::fs::remove_dir_all(&dir).expect("remove");
}

fn calc(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_xlsxcalc"))
        .args(args)
        .output()
        .expect("run")
}

fn text(archive: &[u8], name: &str) -> String {
    String::from_utf8(part(archive, name).expect("part")).expect("text")
}

#[test]
fn rows_are_put_in_and_taken_out_and_references_follow() {
    // `rows.xlsx`: a formula cells share, one over several cells,
    // references to a row, a range and whole columns, from the sheet and
    // from another; merged cells, rules, links, a filter, named ranges.
    let dir = scratch("rows");
    let path = |name: &str| dir.join(name).to_str().expect("path").to_string();
    let (book, more, less, back) = (
        data("rows.xlsx"),
        path("more.xlsx"),
        path("less.xlsx"),
        path("back.xlsx"),
    );
    let said = edit(&[&book, &more, "--insert-rows", "5:6"]);
    assert_eq!(
        String::from_utf8_lossy(&said.stdout),
        "set 0 cells, added 0 rows and 0 sheets, put in 2 rows at row 5\n",
        "{}",
        String::from_utf8_lossy(&said.stderr)
    );
    let written = std::fs::read(&more).expect("read");
    let sheet = text(&written, "xl/worksheets/sheet1.xml");
    for wanted in [
        // The rows below have other numbers, and the new ones are there.
        "<row r=\"4\"><c r=\"A4\"><v>3</v></c>",
        "<row r=\"5\"/><row r=\"6\"/><row r=\"7\"><c r=\"A7\"><v>4</v></c><c r=\"B7\"><v>40</v></c><c r=\"C7\"><f>B7*2</f></c></row>",
        // The formula the cells shared is each cell's own.
        "<c r=\"C2\"><f>B2*2</f></c>",
        "<c r=\"C11\"><f>B11*2</f></c>",
        // A range the rows are put into grows; a fixed row moves too.
        "<c r=\"B12\"><f>SUM(B2:B11)</f></c><c r=\"C12\"><f>SUM(C$2:C11)</f></c>",
        "<c r=\"B13\"><f>B12-B2</f></c><c r=\"C13\"><f t=\"array\" ref=\"C13\">SUM(B2:B11*2)</f></c>",
        // A text that looks like a reference stays; a whole row moves.
        "<f>'Sum up'!A9+Data!B7</f>",
        "<f>IF(B7&gt;B8,\"B5\",B8-B7)</f>",
        "<f>SUM(top)+SUM(7:7)</f>",
        "<dimension ref=\"A1:D14\"/>",
        "topLeftCell=\"A10\"",
        "activeCell=\"B8\" sqref=\"B8:C9\"",
        "<autoFilter ref=\"A1:C11\"/>",
        "<mergeCells count=\"3\"><mergeCell ref=\"A16:C17\"/><mergeCell ref=\"E7:F8\"/><mergeCell ref=\"E2:E10\"/></mergeCells>",
        "<conditionalFormatting sqref=\"B2:B11\"><cfRule type=\"expression\" priority=\"1\"><formula>B2&gt;$B$12/8</formula>",
        "sqref=\"A2:A11\"><formula1>1</formula1><formula2>$B$12</formula2>",
        "sqref=\"A7 A8\"><formula1>$A$2:$A$4</formula1>",
        "<hyperlink ref=\"A8\" location=\"'Sum up'!A1\"/><hyperlink ref=\"A14\" location=\"Data!B7\"/>",
    ] {
        assert!(sheet.contains(wanted), "{wanted}\n{sheet}");
    }
    // The other sheet: what names the sheet follows, and of the formulas
    // cells share only the one that names it is written out.
    let other = text(&written, "xl/worksheets/sheet2.xml");
    for wanted in [
        "<c r=\"A1\"><f>Data!B12</f></c><c r=\"B1\"><f t=\"shared\" ref=\"B1:B3\" si=\"0\">A1*2</f></c>",
        "<c r=\"A2\"><f>Data!B2+1</f></c><c r=\"B2\"><f t=\"shared\" si=\"0\"/></c>",
        "<c r=\"A4\"><f>Data!B4+1</f></c>",
        "<f>SUM(Data!B2:B11)</f>",
        "<f>SUM(Data!B:B)+SUM(top)</f>",
        "<c r=\"A9\"><f>Data!B7</f></c><c r=\"B9\"><f>A9+B5</f></c>",
        "<hyperlink ref=\"B6\" location=\"Data!A11\"/>",
    ] {
        assert!(other.contains(wanted), "{wanted}\n{other}");
    }
    let names = text(&written, "xl/workbook.xml");
    assert!(
        names.contains(
            ">Data!$A$1:$C$11</definedName><definedName name=\"top\">Data!$B$2:$B$4</definedName>"
        ),
        "{names}"
    );
    assert!(part(&written, "xl/calcChain.xml").is_none());
    // Computed, every formula has the value it had.
    let computed = path("computed.xlsx");
    let first = path("first.xlsx");
    assert!(calc(&[&more, &computed]).status.success());
    assert!(calc(&[&book, &first]).status.success());
    assert_eq!(read(&[&computed, "Sum up"]), read(&[&first, "Sum up"]));
    assert_eq!(
        read(&[&computed]),
        "n,v,twice\n1,10,20\n2,20,40\n3,30,60\n\n\n4,40,80\n5,50,100\n6,60,120\n7,70,140\n8,80,160\n,360,720\n,350,\n,80,10,184\n"
    );

    // The rows taken out again: every formula and range is as it was.
    let said = edit(&[&more, &back, "--delete-rows", "5:6", "--keep-results"]);
    assert_eq!(
        String::from_utf8_lossy(&said.stdout),
        "set 0 cells, added 0 rows and 0 sheets, took out 2 rows at row 5\n"
    );
    let again = std::fs::read(&back).expect("read");
    let original = std::fs::read(&book).expect("read");
    let sheet = text(&again, "xl/worksheets/sheet1.xml");
    for wanted in [
        "<c r=\"B10\"><f>SUM(B2:B9)</f></c><c r=\"C10\"><f>SUM(C$2:C9)</f></c>",
        "<f t=\"array\" ref=\"C11\">SUM(B2:B9*2)</f>",
        "<f>SUM(top)+SUM(5:5)</f>",
        "<c r=\"C5\"><f>B5*2</f></c>",
    ] {
        assert!(sheet.contains(wanted), "{wanted}\n{sheet}");
    }
    let tail = |sheet: &str| sheet[sheet.find("</sheetData>").expect("data")..].to_string();
    assert_eq!(
        tail(&sheet),
        tail(&text(&original, "xl/worksheets/sheet1.xml"))
    );
    // But for the note that the first command left: compute on opening.
    assert_eq!(
        text(&again, "xl/workbook.xml").replace("<calcPr fullCalcOnLoad=\"1\"/>", ""),
        text(&original, "xl/workbook.xml")
    );

    // Rows that formulas name are taken out: a range shrinks, and what
    // named nothing else is #REF!, which the output says.
    let said = edit(&[&book, &less, "--delete-rows", "5:6"]);
    assert_eq!(
        String::from_utf8_lossy(&said.stdout),
        "set 0 cells, added 0 rows and 0 sheets, took out 2 rows at row 5; 8 references were to nothing but those rows and are #REF! now, the first in Data!B10\n"
    );
    let written = std::fs::read(&less).expect("read");
    let sheet = text(&written, "xl/worksheets/sheet1.xml");
    for wanted in [
        "<row r=\"5\"><c r=\"A5\"><v>6</v></c><c r=\"B5\"><v>60</v></c><c r=\"C5\"><f>B5*2</f></c></row>",
        "<c r=\"B8\"><f>SUM(B2:B7)</f></c>",
        "<f>'Sum up'!A9+Data!#REF!</f>",
        "<f>IF(#REF!&gt;#REF!,\"B5\",#REF!-#REF!)</f>",
        "<f>SUM(top)+SUM(#REF!)</f>",
        "<autoFilter ref=\"A1:C7\"/>",
        // Cells that were merged within those rows are not any more; the
        // rule for cells that are gone is gone, and so is their link.
        "<mergeCells count=\"2\"><mergeCell ref=\"A12:C13\"/><mergeCell ref=\"E2:E6\"/></mergeCells>",
        "<dataValidations count=\"1\"><dataValidation type=\"whole\" sqref=\"A2:A7\">",
        "<hyperlinks><hyperlink ref=\"A10\" location=\"Data!#REF!\"/></hyperlinks>",
    ] {
        assert!(sheet.contains(wanted), "{wanted}\n{sheet}");
    }
    let other = text(&written, "xl/worksheets/sheet2.xml");
    assert!(other.contains("<c r=\"A1\"><f>Data!B8</f></c>"), "{other}");
    assert!(
        other.contains("<c r=\"A9\"><f>Data!#REF!</f></c>"),
        "{other}"
    );
    assert!(calc(&[&less, &computed]).status.success());
    assert_eq!(
        read(&[&computed, "Sum up"]),
        "270,540\n11,22\n21,42\n31\n270\n#REF!\n#REF!,#REF!\n"
    );
    // All rows of the filter and of a name: the filter and its name go.
    assert!(
        edit(&[&book, &less, "--delete-rows", "1:9"])
            .status
            .success()
    );
    let written = std::fs::read(&less).expect("read");
    let sheet = text(&written, "xl/worksheets/sheet1.xml");
    assert!(
        !sheet.contains("autoFilter") && !sheet.contains("dataValidation"),
        "{sheet}"
    );
    assert!(
        sheet.contains("<pane ySplit=\"1\" topLeftCell=\"A2\""),
        "{sheet}"
    );
    let names = text(&written, "xl/workbook.xml");
    assert!(
        names.contains(
            "<definedNames><definedName name=\"top\">Data!#REF!</definedName></definedNames>"
        ),
        "{names}"
    );

    // New rows look like the row above them (a workbook of LibreOffice).
    assert!(
        edit(&[&data("budget.xlsx"), &more, "--insert-rows", "3"])
            .status
            .success()
    );
    let written = std::fs::read(&more).expect("read");
    let sheet = text(&written, "xl/worksheets/sheet1.xml");
    let from = sheet.find("<row r=\"3\"").expect("row");
    let row = &sheet[from..from + sheet[from..].find("</row>").expect("end")];
    assert!(
        row.contains("<c r=\"A3\" s=\"")
            && row.contains("<c r=\"E3\" s=\"")
            && !row.contains("<v>"),
        "{row}"
    );
    assert!(sheet.contains("<f aca=\"false\">SUM(E2:E5)</f>"), "{sheet}");
    assert!(text(&written, "xl/worksheets/sheet2.xml").contains("Budget!E6"));
    assert_eq!(
        read(&[&more]),
        "Item,Due,Price,Qty,Total\nRent,2026-01-31,1200,12,\n,,,,\nPower,2026-02-28,80.5,12,\nSum,,,,\n"
    );

    // What would be wrong afterwards is refused, and nothing is written.
    std::fs::remove_file(&more).expect("remove");
    for (args, wanted) in [
        (
            &[
                &book[..],
                &more,
                "--delete-rows",
                "11:12",
                "--insert-rows",
                "2",
            ][..],
            "one --insert-rows or --delete-rows a command",
        ),
        (
            &[&book, &more, "--insert-rows", "2", "B2=1"],
            "go in a command of their own",
        ),
        (
            &[&book, &more, "--insert-rows", "0"],
            "is not a row or rows",
        ),
        (
            &[&book, &more, "--delete-rows", "7:3"],
            "the first row comes after the last",
        ),
        (
            &[&book, &more, "--insert-rows", "1:10001"],
            "more than 10000 new rows",
        ),
    ] {
        let ended = edit(args);
        let said = String::from_utf8_lossy(&ended.stderr).into_owned();
        assert!(
            ended.status.code() == Some(1) && said.contains(wanted),
            "{args:?}: {said}"
        );
        assert!(!std::path::Path::new(&more).exists(), "{args:?}");
    }
    std::fs::remove_dir_all(&dir).expect("remove");
}

#[test]
fn charts_and_rules_are_written_and_follow_the_rows() {
    let dir = scratch("charts");
    let path = |name: &str| dir.join(name).to_str().expect("path").to_string();
    let (csv, book, more, less, back, kept) = (
        path("sales.csv"),
        path("book.xlsx"),
        path("more.xlsx"),
        path("less.xlsx"),
        path("back.xlsx"),
        path("kept.xlsx"),
    );
    std::fs::write(
        &csv,
        "Region,Units,Revenue\nNorth,120,2400\nSouth,300,6100\nEast,45,900\nWest,210,4300\n",
    )
    .expect("write");
    let wrote = Command::new(env!("CARGO_BIN_EXE_csv2xlsx"))
        .args(["--header", &book, "--sheet", "Sales & more"])
        .args(["--when", "B2:B5", ">200", "fill=FFC7CE,bold"])
        .args(["--when", "A2:C5", "formula:$C2>$B2*20", "color=FF0000"])
        .args(["--when", "C2:C5", "scale", "F8696B:63BE7B"])
        .args(["--chart", "column; x=A; y=B,C; title=Units & revenue"])
        .args(["--chart", "pie; x=A; y=B; at=J2; size=6x10"])
        .arg(&csv)
        .output()
        .expect("run");
    assert_eq!(
        String::from_utf8_lossy(&wrote.stdout),
        "wrote 5 rows in 1 sheets, 2 charts\n",
        "{}",
        String::from_utf8_lossy(&wrote.stderr)
    );
    let written = std::fs::read(&book).expect("read");
    let sheet = text(&written, "xl/worksheets/sheet1.xml");
    for wanted in [
        "</sheetData><conditionalFormatting sqref=\"B2:B5\"><cfRule type=\"cellIs\" dxfId=\"0\" priority=\"1\" operator=\"greaterThan\"><formula>200</formula></cfRule></conditionalFormatting>",
        "<conditionalFormatting sqref=\"A2:C5\"><cfRule type=\"expression\" dxfId=\"1\" priority=\"2\"><formula>$C2&gt;$B2*20</formula></cfRule></conditionalFormatting>",
        "<cfRule type=\"colorScale\" priority=\"3\">",
        " r:id=\"rId1\"/></worksheet>",
    ] {
        assert!(sheet.contains(wanted), "{wanted}\n{sheet}");
    }
    let styles = text(&written, "xl/styles.xml");
    assert!(
        styles.contains("<dxfs count=\"2\"><dxf><font><b/></font><fill><patternFill><bgColor rgb=\"FFFFC7CE\"/></patternFill></fill></dxf><dxf><font><color rgb=\"FFFF0000\"/></font></dxf></dxfs>"),
        "{styles}"
    );
    // The sheet leads to its drawing, the drawing to the charts, and the
    // charts name the cells.
    assert!(
        text(&written, "xl/worksheets/_rels/sheet1.xml.rels")
            .contains("Target=\"../drawings/drawing1.xml\"")
    );
    let links = text(&written, "xl/drawings/_rels/drawing1.xml.rels");
    assert!(links.contains("Id=\"rId2\"") && links.contains("Target=\"../charts/chart2.xml\""));
    let types = text(&written, "[Content_Types].xml");
    assert!(types.contains("/xl/charts/chart2.xml") && types.contains("/xl/drawings/drawing1.xml"));
    let rows = |archive: &[u8]| -> Vec<String> {
        text(archive, "xl/drawings/drawing1.xml")
            .split("<xdr:row>")
            .skip(1)
            .map(|rest| rest.split('<').next().unwrap_or_default().to_string())
            .collect()
    };
    let cells = |archive: &[u8], name: &str| -> Vec<String> {
        text(archive, name)
            .split("<c:f>")
            .skip(1)
            .map(|rest| rest.split('<').next().unwrap_or_default().to_string())
            .collect()
    };
    assert_eq!(rows(&written), ["1", "16", "1", "11"]);
    assert_eq!(
        cells(&written, "xl/charts/chart1.xml"),
        [
            "'Sales &amp; more'!$B$1",
            "'Sales &amp; more'!$A$2:$A$5",
            "'Sales &amp; more'!$B$2:$B$5",
            "'Sales &amp; more'!$C$1",
            "'Sales &amp; more'!$A$2:$A$5",
            "'Sales &amp; more'!$C$2:$C$5"
        ]
    );
    // The cells are those of the CSV.
    assert_eq!(
        read(&[&book]),
        "Region,Units,Revenue\nNorth,120,2400\nSouth,300,6100\nEast,45,900\nWest,210,4300\n"
    );

    // Rows put in: the charts show the larger ranges, what lies below the
    // new rows moves down and what reaches over them grows.
    let said = edit(&[&book, &more, "--insert-rows", "3:4"]);
    assert!(
        said.status.success(),
        "{}",
        String::from_utf8_lossy(&said.stderr)
    );
    let written = std::fs::read(&more).expect("read");
    assert_eq!(rows(&written), ["1", "18", "1", "13"]);
    assert_eq!(
        cells(&written, "xl/charts/chart2.xml"),
        [
            "'Sales &amp; more'!$B$1",
            "'Sales &amp; more'!$A$2:$A$7",
            "'Sales &amp; more'!$B$2:$B$7"
        ]
    );
    let sheet = text(&written, "xl/worksheets/sheet1.xml");
    assert!(sheet.contains("<conditionalFormatting sqref=\"A2:C7\"><cfRule type=\"expression\" dxfId=\"1\" priority=\"2\"><formula>$C2&gt;$B2*20</formula>"), "{sheet}");

    // The first row of the rules taken out: their formula is that of the
    // row which is first now, not an error. Above a chart: it moves up.
    let said = edit(&[&book, &less, "--delete-rows", "1:2"]);
    assert_eq!(
        String::from_utf8_lossy(&said.stdout),
        "set 0 cells, added 0 rows and 0 sheets, took out 2 rows at row 1; 3 references were to nothing but those rows and are #REF! now, the first in the chart xl/charts/chart1.xml\n",
        "{}",
        String::from_utf8_lossy(&said.stderr)
    );
    let written = std::fs::read(&less).expect("read");
    assert_eq!(rows(&written), ["0", "14", "0", "9"]);
    assert_eq!(
        cells(&written, "xl/charts/chart1.xml")[..3],
        [
            "'Sales &amp; more'!#REF!",
            "'Sales &amp; more'!$A$1:$A$3",
            "'Sales &amp; more'!$B$1:$B$3"
        ]
    );
    let sheet = text(&written, "xl/worksheets/sheet1.xml");
    assert!(sheet.contains("<conditionalFormatting sqref=\"A1:C3\"><cfRule type=\"expression\" dxfId=\"1\" priority=\"2\"><formula>$C1&gt;$B1*20</formula>"), "{sheet}");

    // Put in and taken out again: as it was.
    let said = edit(&[&more, &back, "--delete-rows", "3:4"]);
    assert!(
        said.status.success(),
        "{}",
        String::from_utf8_lossy(&said.stderr)
    );
    let (first, again) = (
        std::fs::read(&book).expect("read"),
        std::fs::read(&back).expect("read"),
    );
    for name in [
        "xl/charts/chart1.xml",
        "xl/charts/chart2.xml",
        "xl/drawings/drawing1.xml",
        "xl/worksheets/sheet1.xml",
    ] {
        assert_eq!(text(&first, name), text(&again, name), "{name}");
    }

    // A chart of another program keeps the values of its cells beside
    // their names: those of cells that are others now are left out, the
    // others stay, and so does a picture's place that is fixed.
    let mut archive = zip::Writer::default();
    for name in [
        "[Content_Types].xml",
        "_rels/.rels",
        "xl/workbook.xml",
        "xl/_rels/workbook.xml.rels",
        "xl/styles.xml",
        "xl/worksheets/sheet1.xml",
        "xl/worksheets/_rels/sheet1.xml.rels",
        "xl/drawings/drawing1.xml",
        "xl/drawings/_rels/drawing1.xml.rels",
        "xl/charts/chart1.xml",
        "xl/charts/chart2.xml",
    ] {
        let mut part = text(&first, name);
        if name == "xl/charts/chart2.xml" {
            part = part
                .replace(
                    "$B$5</c:f></c:numRef>",
                    "$B$5</c:f><c:numCache><c:formatCode>General</c:formatCode><c:ptCount val=\"4\"/><c:pt idx=\"0\"><c:v>120</c:v></c:pt></c:numCache></c:numRef>",
                )
                .replace(
                    "<c:cat><c:strRef><c:f>'Sales &amp; more'!$A$2:$A$5</c:f>",
                    "<c:cat><c:strRef><c:f>[1]Other!$A$2:$A$5</c:f><c:strCache><c:ptCount val=\"1\"/><c:pt idx=\"0\"><c:v>North</c:v></c:pt></c:strCache>",
                );
            assert!(part.contains("numCache") && part.contains("strCache"));
        }
        if name == "xl/drawings/drawing1.xml" {
            part = part.replacen(
                "<xdr:twoCellAnchor>",
                "<xdr:twoCellAnchor editAs=\"absolute\">",
                1,
            );
        }
        archive.add(name, part.as_bytes()).expect("add");
    }
    std::fs::write(&kept, archive.finish().expect("finish")).expect("write");
    let said = edit(&[&kept, &more, "--insert-rows", "3"]);
    assert!(
        said.status.success(),
        "{}",
        String::from_utf8_lossy(&said.stderr)
    );
    let written = std::fs::read(&more).expect("read");
    let chart = text(&written, "xl/charts/chart2.xml");
    assert!(
        chart.contains(
            "<c:cat><c:strRef><c:f>[1]Other!$A$2:$A$5</c:f><c:strCache><c:ptCount val=\"1\"/>"
        ),
        "{chart}"
    );
    assert!(
        chart.contains(
            "<c:val><c:numRef><c:f>'Sales &amp; more'!$B$2:$B$6</c:f></c:numRef></c:val>"
        ),
        "{chart}"
    );
    assert_eq!(rows(&written), ["1", "16", "1", "12"]);
    // What names the cells and is not rewritten is refused as before, and
    // so is a shape that shows a cell.
    for (name, part, wanted) in [
        (
            "xl/pivotCache/pivotCacheDefinition1.xml",
            "<pivotCacheDefinition><cacheSource type=\"worksheet\"><worksheetSource ref=\"A1:C5\" sheet=\"Sales &amp; more\"/></cacheSource></pivotCacheDefinition>".to_string(),
            "is named in xl/pivotCache/pivotCacheDefinition1.xml",
        ),
        (
            "xl/drawings/drawing1.xml",
            text(&first, "xl/drawings/drawing1.xml").replace(
                "<xdr:clientData/></xdr:twoCellAnchor></xdr:wsDr>",
                "<xdr:clientData/></xdr:twoCellAnchor><xdr:twoCellAnchor><xdr:sp macro=\"\" textlink=\"$A$2\"/></xdr:twoCellAnchor></xdr:wsDr>",
            ),
            "a shape that shows the text of a cell",
        ),
    ] {
        let mut archive = zip::Writer::default();
        for member in zip::members(&first).expect("archive") {
            let had = String::from_utf8_lossy(member.name).into_owned();
            if had != name {
                archive
                    .add(&had, &member.bytes(1 << 20).expect("content"))
                    .expect("add");
            }
        }
        archive.add(name, part.as_bytes()).expect("add");
        std::fs::write(&kept, archive.finish().expect("finish")).expect("write");
        let _ = std::fs::remove_file(&more);
        let ended = edit(&[&kept, &more, "--insert-rows", "3"]);
        let said = String::from_utf8_lossy(&ended.stderr).into_owned();
        assert!(
            ended.status.code() == Some(1) && said.contains(wanted),
            "{name}: {said}"
        );
        assert!(!std::path::Path::new(&more).exists(), "{name}");
    }
}

#[test]
fn charts_and_rules_are_added_to_a_workbook_and_take_new_rows_in() {
    let dir = scratch("adorn");
    let path = |name: &str| dir.join(name).to_str().expect("path").to_string();
    let (csv, sums, more, book, once, twice, grown) = (
        path("sales.csv"),
        path("sums.csv"),
        path("more.csv"),
        path("book.xlsx"),
        path("once.xlsx"),
        path("twice.xlsx"),
        path("grown.xlsx"),
    );
    std::fs::write(
        &csv,
        "Region,Units,Revenue\nNorth,120,2400\nSouth,300,6100\nEast,45,900\nWest,210,4300\n",
    )
    .expect("write");
    std::fs::write(
        &sums,
        "Units,\"=SUM(Sales!B2:B5)\"\nFirst,\"=SUM(Sales!B2:B3)\"\nLast,=Sales!B5\n",
    )
    .expect("write");
    std::fs::write(&more, "Middle,500,9000\nCoast,50,1000\n").expect("write");
    let wrote = Command::new(env!("CARGO_BIN_EXE_csv2xlsx"))
        .args(["--header", "--formulas", &book, "--sheet", "Sales"])
        .args([
            "--filter", "--merge", "E4:F5", &csv, "--sheet", "Sums", &sums,
        ])
        .output()
        .expect("run");
    assert!(wrote.status.success());
    let ok = |said: &Output, wanted: &str| {
        assert_eq!(
            String::from_utf8_lossy(&said.stdout),
            wanted,
            "{}",
            String::from_utf8_lossy(&said.stderr)
        );
    };

    // Into a workbook without a drawing, and then into one that has it.
    let said = edit(&[
        &book,
        &once,
        "--header",
        "--when",
        "B2:B5",
        ">200",
        "fill=FFC7CE",
        "--when",
        "C2:C5",
        "bar",
        "638EC6",
        "--chart",
        "column; x=A; y=B,C; line=C; right=C; labels; colors=1F77B4,D62728; title=Both",
    ]);
    ok(
        &said,
        "added 2 conditional formats and 1 charts to the sheet \"Sales\"\n",
    );
    let said = edit(&[
        &once,
        &twice,
        "--header",
        "--when",
        "A2:C5",
        "formula:$B2<100",
        "bold",
        "--chart",
        "pie; x=A; y=B; at=L2",
    ]);
    ok(
        &said,
        "added 1 conditional formats and 1 charts to the sheet \"Sales\"\n",
    );
    let (first, written) = (
        std::fs::read(&book).expect("read"),
        std::fs::read(&twice).expect("read"),
    );
    let sheet = text(&written, "xl/worksheets/sheet1.xml");
    // After the merged cells, in the order they were asked for, and the
    // link to the drawing once, last.
    assert!(
        sheet.contains("</mergeCells><conditionalFormatting sqref=\"B2:B5\"><cfRule type=\"cellIs\" dxfId=\"0\" priority=\"1\""),
        "{sheet}"
    );
    assert!(sheet.contains("<cfRule type=\"dataBar\" priority=\"2\">"));
    assert!(sheet.contains("<conditionalFormatting sqref=\"A2:C5\"><cfRule type=\"expression\" dxfId=\"1\" priority=\"3\"><formula>$B2&lt;100</formula></cfRule></conditionalFormatting><drawing "), "{sheet}");
    assert_eq!(sheet.matches("<drawing ").count(), 1);
    assert!(text(&written, "xl/styles.xml").contains("</cellStyles><dxfs count=\"2\"><dxf><fill><patternFill><bgColor rgb=\"FFFFC7CE\"/></patternFill></fill></dxf><dxf><font><b/></font></dxf></dxfs></styleSheet>"));
    let links = text(&written, "xl/drawings/_rels/drawing1.xml.rels");
    assert!(links.contains("Id=\"rId1\"") && links.contains("Target=\"/xl/charts/chart1.xml\""));
    assert!(links.contains("Id=\"rId2\"") && links.contains("Target=\"/xl/charts/chart2.xml\""));
    let drawing = text(&written, "xl/drawings/drawing1.xml");
    assert_eq!(drawing.matches("<xdr:twoCellAnchor").count(), 2);
    assert!(
        drawing.contains("<xdr:cNvPr id=\"3\" name=\"Chart 3\"/>")
            && drawing.contains("r:id=\"rId2\"")
    );
    assert!(drawing.ends_with("</xdr:twoCellAnchor></xdr:wsDr>"));
    let types = text(&written, "[Content_Types].xml");
    for part in [
        "/xl/drawings/drawing1.xml",
        "/xl/charts/chart1.xml",
        "/xl/charts/chart2.xml",
    ] {
        assert_eq!(types.matches(part).count(), 1, "{part}");
    }
    // A line over the columns that is read from the axis at the right.
    let chart = text(&written, "xl/charts/chart1.xml");
    for wanted in [
        "</c:barChart><c:lineChart>",
        "<c:axId val=\"100000003\"/><c:axId val=\"100000004\"/></c:lineChart>",
        "<c:crosses val=\"max\"/>",
        "<c:delete val=\"1\"/>",
        "<a:srgbClr val=\"D62728\"/>",
        "<c:showVal val=\"1\"/>",
        "<c:f>'Sales'!$C$2:$C$5</c:f>",
    ] {
        assert!(chart.contains(wanted), "{wanted}\n{chart}");
    }
    assert_eq!(chart.matches("<c:ser>").count(), 2);
    // Everything else is as it was, and so are the cells.
    for name in ["xl/workbook.xml", "xl/worksheets/sheet2.xml", "_rels/.rels"] {
        assert_eq!(text(&first, name), text(&written, name), "{name}");
    }
    assert_eq!(read(&[&book]), read(&[&twice]));

    // Rows added below: what ended at the last row takes them in, on this
    // sheet and on the other; what ended above it does not, nor cells that
    // are shown as one.
    let said = edit(&[&twice, &grown, "--rows", &more, "--extend"]);
    ok(
        &said,
        "set 0 cells, added 2 rows and 0 sheets; what ended at row 5 takes the new rows in\n",
    );
    let written = std::fs::read(&grown).expect("read");
    let sheet = text(&written, "xl/worksheets/sheet1.xml");
    for wanted in [
        "<autoFilter ref=\"A1:C7\"/>",
        "<mergeCell ref=\"E4:F5\"/>",
        "<conditionalFormatting sqref=\"B2:B7\">",
        "<conditionalFormatting sqref=\"A2:C7\">",
        "<row r=\"7\"><c r=\"A7\" t=\"inlineStr\"><is><t>Coast</t></is></c>",
    ] {
        assert!(sheet.contains(wanted), "{wanted}\n{sheet}");
    }
    let sums_sheet = text(&written, "xl/worksheets/sheet2.xml");
    assert!(
        sums_sheet.contains("<f>SUM(Sales!B2:B7)</f>"),
        "{sums_sheet}"
    );
    assert!(
        sums_sheet.contains("<f>SUM(Sales!B2:B3)</f>") && sums_sheet.contains("<f>Sales!B5</f>")
    );
    assert!(text(&written, "xl/charts/chart1.xml").contains("<c:f>'Sales'!$C$2:$C$7</c:f>"));
    assert!(text(&written, "xl/charts/chart2.xml").contains("<c:f>'Sales'!$A$2:$A$7</c:f>"));
    let computed = path("computed.xlsx");
    assert!(calc(&[&grown, &computed]).status.success());
    assert_eq!(
        read(&[&computed, "Sums"]),
        "Units,1225\nFirst,420\nLast,210\n"
    );
    // Without the option the rows are added and nothing takes them in.
    let said = edit(&[&twice, &grown, "--rows", &more]);
    ok(&said, "set 0 cells, added 2 rows and 0 sheets\n");
    let written = std::fs::read(&grown).expect("read");
    assert!(text(&written, "xl/charts/chart1.xml").contains("<c:f>'Sales'!$C$2:$C$5</c:f>"));

    // A sheet a chart shows can be sorted, if no formula names it.
    let plain = path("plain.xlsx");
    let wrote = Command::new(env!("CARGO_BIN_EXE_csv2xlsx"))
        .args(["--header", &plain, "--chart", "column; x=A; y=B", &csv])
        .output()
        .expect("run");
    assert!(wrote.status.success());
    let said = edit(&[&plain, &grown, "--header", "--sort", "B:desc"]);
    ok(
        &said,
        "set 0 cells, added 0 rows and 0 sheets, sorted 4 rows\n",
    );
    assert!(read(&[&grown]).starts_with("Region,Units,Revenue\nSouth,300,6100\nWest,210,4300\n"));
    assert_eq!(
        text(
            &std::fs::read(&plain).expect("read"),
            "xl/charts/chart1.xml"
        ),
        text(
            &std::fs::read(&grown).expect("read"),
            "xl/charts/chart1.xml"
        )
    );

    // What is not possible is said, and nothing is written.
    let _ = std::fs::remove_file(&grown);
    for (args, wanted) in [
        (
            &[&book[..], &grown, "--chart", "column; y=B", "B2=1"][..],
            "go in a command of their own",
        ),
        (
            &[&book, &grown, "--extend", "B2=1"],
            "--extend is for --rows",
        ),
        (
            &[&book, &grown, "--chart", "cake; y=B"],
            "is no kind of chart",
        ),
        (
            &[&book, &grown, "--when", "B2:B5", "odd", "bold"],
            "is no condition",
        ),
        (
            &[&book, &grown, "--sheet", "None", "--chart", "column; y=B"],
            "there is no sheet",
        ),
    ] {
        let ended = edit(args);
        let said = String::from_utf8_lossy(&ended.stderr).into_owned();
        assert!(
            ended.status.code() == Some(1) && said.contains(wanted),
            "{args:?}: {said}"
        );
        assert!(!std::path::Path::new(&grown).exists(), "{args:?}");
    }
    std::fs::remove_dir_all(&dir).expect("remove");
}

#[test]
fn trend_lines_icons_and_bars_are_written_and_a_sheet_goes_with_its_charts() {
    let dir = scratch("newer");
    let path = |name: &str| dir.join(name).to_str().expect("path").to_string();
    let (csv, two, book, moved, added, without) = (
        path("sales.csv"),
        path("two.csv"),
        path("book.xlsx"),
        path("moved.xlsx"),
        path("added.xlsx"),
        path("without.xlsx"),
    );
    std::fs::write(
        &csv,
        "Region,Units,Revenue\nNorth,120,2400\nSouth,300,6100\nEast,45,900\nWest,210,4300\n",
    )
    .expect("write");
    std::fs::write(&two, "a,b\n1,-2\n3,4\n").expect("write");
    let wrote = Command::new(env!("CARGO_BIN_EXE_csv2xlsx"))
        .args(["--header", &book, "--sheet", "Sales"])
        .args(["--chart", "column; x=A; y=B,C; trend=C"])
        .args(["--when", "B2:B5", "icons", "3TrafficLights1"])
        .args([
            "--when",
            "C2:C5",
            "bar",
            "63BE7B,solid,min=0,negative=FF0000",
        ])
        .args([
            &csv, "--sheet", "Other", "--when", "A2:A3", "bar", "5B9BD5", &two,
        ])
        .output()
        .expect("run");
    assert!(
        wrote.status.success(),
        "{}",
        String::from_utf8_lossy(&wrote.stderr)
    );
    let bytes = std::fs::read(&book).expect("read");
    let chart = text(&bytes, "xl/charts/chart1.xml");
    assert_eq!(
        chart.matches("<c:trendlineType val=\"linear\"/>").count(),
        1
    );
    let sheet = text(&bytes, "xl/worksheets/sheet1.xml");
    assert!(
        sheet.contains("<iconSet iconSet=\"3TrafficLights1\">"),
        "{sheet}"
    );
    assert!(sheet.contains("<x14:id>{A6E1DE00-0001-4000-8000-000000000002}</x14:id>"));
    assert!(sheet.ends_with("<xm:sqref>C2:C5</xm:sqref></x14:conditionalFormatting></x14:conditionalFormattings></ext></extLst></worksheet>"), "{sheet}");
    assert!(!text(&bytes, "xl/worksheets/sheet2.xml").contains("extLst"));

    // Rows put in: the bars of the newer kind are over the same cells.
    let said = edit(&[&book, &moved, "--insert-rows", "3:4"]);
    assert!(
        said.status.success(),
        "{}",
        String::from_utf8_lossy(&said.stderr)
    );
    let sheet = text(
        &std::fs::read(&moved).expect("read"),
        "xl/worksheets/sheet1.xml",
    );
    assert!(
        sheet.contains("<conditionalFormatting sqref=\"C2:C7\">"),
        "{sheet}"
    );
    assert!(sheet.contains("<xm:sqref>C2:C7</xm:sqref>"), "{sheet}");
    // All their cells taken out: both parts of the rule go.
    let said = edit(&[&book, &moved, "--delete-rows", "2:5"]);
    assert!(
        said.status.success(),
        "{}",
        String::from_utf8_lossy(&said.stderr)
    );
    let sheet = text(
        &std::fs::read(&moved).expect("read"),
        "xl/worksheets/sheet1.xml",
    );
    assert!(
        !sheet.contains("cfRule") && !sheet.contains("sqref"),
        "{sheet}"
    );
    // And the list that held the second: Excel takes a file with an empty one for damaged.
    assert!(!sheet.contains("ext"), "{sheet}");

    // Icons of the newer sets stand at the end of the sheet only, with
    // steps of one's own; a curve and bars of error in a chart.
    let said = edit(&[
        &book,
        &added,
        "--sheet",
        "Other",
        "--header",
        "--when",
        "A2:A3",
        "icons",
        "3Stars,at=1:3,numbers,only",
        "--when",
        "B2:B3",
        "icons",
        "5Boxes",
        "--chart",
        "scatter; x=A; y=B; trend; fit=poly2; equation; errors=10%",
    ]);
    assert!(
        said.status.success(),
        "{}",
        String::from_utf8_lossy(&said.stderr)
    );
    let bytes = std::fs::read(&added).expect("read");
    let sheet = text(&bytes, "xl/worksheets/sheet2.xml");
    assert_eq!(sheet.matches("<cfRule").count(), 1, "{sheet}");
    assert!(sheet.contains("<x14:cfRule type=\"iconSet\" priority=\"2\" id=\"{A6E1DE00-0002-4000-8000-000000000002}\"><x14:iconSet iconSet=\"3Stars\" showValue=\"0\"><x14:cfvo type=\"percent\"><xm:f>0</xm:f></x14:cfvo><x14:cfvo type=\"num\"><xm:f>1</xm:f></x14:cfvo><x14:cfvo type=\"num\"><xm:f>3</xm:f></x14:cfvo></x14:iconSet></x14:cfRule><xm:sqref>A2:A3</xm:sqref>"), "{sheet}");
    assert!(sheet.contains("priority=\"3\"") && sheet.contains("iconSet=\"5Boxes\""));
    let chart = text(&bytes, "xl/charts/chart2.xml");
    assert!(chart.contains("<c:trendlineType val=\"poly\"/><c:order val=\"2\"/><c:dispRSqr val=\"0\"/><c:dispEq val=\"1\"/></c:trendline><c:errBars><c:errDir val=\"y\"/>"), "{chart}");
    let said = edit(&[&added, &moved, "--sheet", "Other", "--insert-rows", "2"]);
    assert!(
        said.status.success(),
        "{}",
        String::from_utf8_lossy(&said.stderr)
    );
    let sheet = text(
        &std::fs::read(&moved).expect("read"),
        "xl/worksheets/sheet2.xml",
    );
    assert!(
        sheet.contains("<xm:sqref>A3:A4</xm:sqref>")
            && sheet.contains("<xm:sqref>B3:B4</xm:sqref>"),
        "{sheet}"
    );

    // Added to a workbook: into the list the sheet has, and into a new one.
    for (sheet, part) in [
        ("Sales", "xl/worksheets/sheet1.xml"),
        ("Other", "xl/worksheets/sheet2.xml"),
    ] {
        let said = edit(&[
            &book,
            &added,
            "--sheet",
            sheet,
            "--when",
            "A2:A3",
            "bar",
            "AA00AA,solid",
            "--when",
            "B2:B3",
            "icons",
            "5Arrows:reverse",
        ]);
        assert!(
            said.status.success(),
            "{}",
            String::from_utf8_lossy(&said.stderr)
        );
        let sheet = text(&std::fs::read(&added).expect("read"), part);
        assert_eq!(
            sheet.matches("<x14:conditionalFormattings>").count(),
            1,
            "{sheet}"
        );
        assert_eq!(
            sheet.matches("<extLst><ext xmlns:x14").count() - 1,
            sheet.matches("<x14:cfRule").count(),
            "{sheet}"
        );
        assert!(sheet.ends_with("<xm:sqref>A2:A3</xm:sqref></x14:conditionalFormatting></x14:conditionalFormattings></ext></extLst></worksheet>"), "{sheet}");
        assert!(sheet.contains("<iconSet iconSet=\"5Arrows\" reverse=\"1\">"));
    }

    // A sheet goes with its chart, its drawing and what leads to them.
    let said = edit(&[&book, &without, "--delete-sheet", "Sales"]);
    assert_eq!(
        String::from_utf8_lossy(&said.stdout),
        "set 0 cells, added 0 rows and 0 sheets, deleted 1 sheets\n",
        "{}",
        String::from_utf8_lossy(&said.stderr)
    );
    let bytes = std::fs::read(&without).expect("read");
    for name in [
        "xl/charts/chart1.xml",
        "xl/drawings/drawing1.xml",
        "xl/drawings/_rels/drawing1.xml.rels",
        "xl/worksheets/_rels/sheet1.xml.rels",
        "xl/worksheets/sheet1.xml",
    ] {
        assert!(part(&bytes, name).is_none(), "{name}");
    }
    let types = text(&bytes, "[Content_Types].xml");
    assert!(
        !types.contains("chart") && !types.contains("drawing"),
        "{types}"
    );
    assert_eq!(read(&[&without, "Other"]), "a,b\n1,-2\n3,4\n");
    let said = edit(&[
        &book,
        &added,
        "--sheet",
        "Other",
        "--chart",
        "pie; y=Sales!B",
    ]);
    assert!(!said.status.success());
    let said = edit(&[&added, &without, "--delete-sheet", "Other"]);
    assert!(said.status.success());
}
