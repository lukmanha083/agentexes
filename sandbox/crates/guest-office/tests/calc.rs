//! Runs `xlsxcalc` and reads what it wrote back with `xlsx2csv`.
//!
//! `formulas.xlsx` holds 279 formulas and the results LibreOffice 26
//! computed for them; `calc.xlsx` is written by hand (`data/make.py`), with
//! what LibreOffice computes otherwise than Excel, and what the program
//! must leave without a value.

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
        "xlsxcalc" => env!("CARGO_BIN_EXE_xlsxcalc"),
        "xlsxedit" => env!("CARGO_BIN_EXE_xlsxedit"),
        "csv2xlsx" => env!("CARGO_BIN_EXE_csv2xlsx"),
        _ => env!("CARGO_BIN_EXE_xlsx2csv"),
    };
    Command::new(path).args(args).output().expect("run")
}

fn out(program: &str, args: &[&str]) -> String {
    let done = run(program, args);
    assert!(
        done.status.success(),
        "{program}: {}{}",
        String::from_utf8_lossy(&done.stdout),
        String::from_utf8_lossy(&done.stderr)
    );
    String::from_utf8(done.stdout).expect("text")
}

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("guest-office-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("directory");
    dir
}

#[test]
fn formulas_are_computed_as_libreoffice_computed_them() {
    // Every function the program has, on a sheet of data: what LibreOffice
    // stored is what the program computes.
    assert_eq!(
        out(
            "xlsxcalc",
            &["--check", &data("formulas.xlsx"), "--date", "2026-12-17"]
        ),
        "LibreOffice wrote this workbook; the results are Excel's (--as libreoffice for LibreOffice's)\nchecked 279 formulas in 1 sheets: all as the file has them\n"
    );
    // A workbook LibreOffice wrote, with formulas across sheets.
    assert_eq!(
        out("xlsxcalc", &["--check", &data("budget.xlsx")]),
        "LibreOffice wrote this workbook; the results are Excel's (--as libreoffice for LibreOffice's)\nchecked 5 formulas in 2 sheets: all as the file has them\n"
    );

    // A value is changed, which takes the results out; they are computed
    // anew, and those that depend on the value are others than before.
    let dir = scratch("calc");
    let path = |name: &str| dir.join(name).to_str().expect("path").to_string();
    let (edited, computed) = (path("edited.xlsx"), path("computed.xlsx"));
    out(
        "xlsxedit",
        &[
            &data("formulas.xlsx"),
            &edited,
            "--sheet",
            "Data",
            "C2=1120",
        ],
    );
    let before = out("xlsx2csv", &[&data("formulas.xlsx")]);
    let without = out("xlsx2csv", &[&edited]);
    assert!(without.starts_with(",1+2*3\n,(1+2)*3\n"), "{without}");
    assert_eq!(
        out("xlsxcalc", &[&edited, &computed, "--date", "2026-12-17"]),
        "computed 279 formulas in 1 sheets\nLibreOffice wrote this workbook; the results are Excel's (--as libreoffice for LibreOffice's)\n"
    );
    let after = out("xlsx2csv", &[&computed]);
    let (before, after): (Vec<&str>, Vec<&str>) =
        (before.lines().collect(), after.lines().collect());
    assert_eq!(before.len(), after.len());
    assert_eq!(after[0], "7,1+2*3");
    let line = |lines: &[&str], formula: &str| {
        lines
            .iter()
            .find(|line| line.ends_with(formula))
            .unwrap_or_else(|| panic!("{formula}"))
            .to_string()
    };
    assert_eq!(line(&before, ",Data!C2+Data!C3"), "200,Data!C2+Data!C3");
    assert_eq!(line(&after, ",Data!C2+Data!C3"), "1200,Data!C2+Data!C3");
    assert_eq!(line(&after, ",SUM(Data!C:C)"), "1765,SUM(Data!C:C)");
    assert_eq!(
        line(&after, "MAXIFS(Data!C2:C9,Data!A2:A9,\"\"EU\"\")\""),
        "1120,\"_xlfn.MAXIFS(Data!C2:C9,Data!A2:A9,\"\"EU\"\")\""
    );
    let changed = before.iter().zip(&after).filter(|(a, b)| a != b).count();
    assert!((30..80).contains(&changed), "{changed}");
    // What it wrote is what it computes, and the rest of the file is there.
    assert_eq!(
        out("xlsxcalc", &["--check", &computed, "--date", "2026-12-17"]),
        "LibreOffice wrote this workbook; the results are Excel's (--as libreoffice for LibreOffice's)\nchecked 279 formulas in 1 sheets: all as the file has them\n"
    );
    assert_eq!(
        out("xlsx2csv", &[&computed, "Data"]),
        out("xlsx2csv", &[&edited, "Data"])
    );
    // Another day gives another TODAY().
    let failed = run("xlsxcalc", &["--check", &computed, "--date", "2027-01-05"]);
    assert!(!failed.status.success());
    assert!(String::from_utf8_lossy(&failed.stdout).contains("computed 46392, the file has 46373"));
    std::fs::remove_dir_all(&dir).expect("remove");
}

#[test]
fn what_is_not_sure_has_no_value() {
    let dir = scratch("unsure");
    let computed = dir.join("out.xlsx");
    let computed = computed.to_str().expect("path");
    assert_eq!(
        out("xlsxcalc", &[&data("calc.xlsx"), computed]),
        "computed 20 formulas in 1 sheets\n\
         not computed: 9 formulas, and 4 that use them; they have no value in the result\n\
         \x20 Calc!B5: a formula that needs its own result (a circular reference)\n\
         \x20 Calc!A6: XIRR is not a function this program has\n\
         \x20 Calc!A7: an array formula that fills several cells\n\
         \x20 Calc!B7: a cell of an array formula\n\
         \x20 Calc!A10: a lookup by approximation in a range that is not in order (for an exact one, give FALSE or 0 as the last argument)\n\
         \x20 Calc!B10: the text \"1/2/2026\", which Excel may or may not read as a number or a date\n\
         \x20 Calc!C10: a range where one value is expected (an array formula, perhaps)\n\
         \x20 Calc!A13: a range where one value is expected (an array formula, perhaps)\n\
         \x20 Calc!C13: the formula ends too early\n"
    );
    // A formula shared by three cells, names of the workbook and of a
    // sheet, another sheet; a branch that is not taken is not computed; and
    // where LibreOffice is not Excel, Excel's result: TRUE is more than any
    // number, a text among SUM's arguments is a number, COUNT does not
    // count an error. The results the file had for what is not computed
    // (0.5, 1.5, 40, 41) are gone.
    assert_eq!(
        out("xlsx2csv", &[computed]),
        "10,20,30\n1,2,3\n5,7,12\n45,90,101\n,,\n,,1\n,,\nTRUE,22,#NUM!\na1TRUE,0,#REF!\n,,\n#VALUE!,100,100%\n16,TRUE,\n,#REF!,\n"
    );
    // The program that opens the file is told to compute.
    let archive = std::fs::read(computed).expect("read");
    let members = guest_office::zip::members(&archive).expect("archive");
    let workbook = members
        .iter()
        .find(|m| m.name == b"xl/workbook.xml")
        .expect("workbook")
        .bytes(1 << 20)
        .expect("content");
    assert!(String::from_utf8_lossy(&workbook).contains("fullCalcOnLoad=\"1\""));
    // The formulas are as they were, also the one that is not computed.
    let sheet = members
        .iter()
        .find(|m| m.name == b"xl/worksheets/sheet1.xml")
        .expect("sheet")
        .bytes(1 << 20)
        .expect("content");
    let sheet = String::from_utf8_lossy(&sheet);
    assert!(sheet.contains("<c r=\"A6\"><f>XIRR(A1:A3,B1:B3)</f></c><c r=\"B6\"><f>A6+1</f></c><c r=\"C6\"><f>IF(TRUE,1,A6)</f><v>1</v></c>"), "{sheet}");
    assert!(
        sheet.contains("<c r=\"C2\"><f t=\"shared\" si=\"0\"/><v>3</v></c>"),
        "{sheet}"
    );
    assert!(
        sheet.contains("<c r=\"A9\" t=\"str\"><f>CONCATENATE(\"a\",1,TRUE)</f><v>a1TRUE</v></c>"),
        "{sheet}"
    );
    // The result the file had for the shared formula in C2 was wrong.
    let check = run("xlsxcalc", &["--check", &data("calc.xlsx")]);
    assert!(!check.status.success());
    assert!(String::from_utf8_lossy(&check.stdout).starts_with(
        "checked 1 formulas in 1 sheets: 1 differ from the file\n  Calc!C2: computed 3, the file has 999\n"
    ));

    // Not a workbook, and no file.
    let none = run("xlsxcalc", &[&data("contract.docx"), computed]);
    assert!(!none.status.success());
    assert!(String::from_utf8_lossy(&none.stderr).contains("not an Excel workbook"));
    assert_eq!(run("xlsxcalc", &[]).status.code(), Some(2));
    std::fs::remove_dir_all(&dir).expect("remove");
}

#[test]
fn formulas_of_a_new_workbook_are_computed_in_their_order() {
    // An invoice from CSV: each line's amount, a discount by a table of
    // thresholds, the sum, the tax and a date, written in an order in which
    // nothing can be computed from top to bottom. The net amount is the
    // number a sheet holds for 144.36, as Excel writes it too.
    let dir = scratch("order");
    let path = |name: &str| dir.join(name).to_str().expect("path").to_string();
    std::fs::write(
        path("Invoice.csv"),
        "Total,=B2+B3,\nNet,=SUM(D6:D8)-B4,\nTax,\"=ROUND(B2*Rates!B1,2)\",\nDiscount,\"=ROUND(SUM(D6:D8)*VLOOKUP(SUM(D6:D8),Rates!A3:B5,2),2)\",\nItem,Units,Price,Amount\nBolt,120,0.35,=B6*C6\nNut,300,0.1,=B7*C7\nGear,4,19.99,=B8*C8\nDue,\"=TEXT(DATE(2026,12,17)+30,\"\"yyyy-mm-dd\"\")\",\nWords,\"=IF(B1>100,\"\"large\"\",\"\"small\"\")&\"\" order of \"\"&COUNTA(A6:A8)&\"\" items\"\"\",\n",
    )
    .expect("write");
    std::fs::write(
        path("Rates.csv"),
        "VAT,0.19\nFrom,Discount\n0,0\n100,0.05\n1000,0.1\n",
    )
    .expect("write");
    let (book, computed) = (path("book.xlsx"), path("computed.xlsx"));
    out(
        "csv2xlsx",
        &[
            "--formulas",
            &book,
            &path("Invoice.csv"),
            &path("Rates.csv"),
        ],
    );
    assert_eq!(
        out("xlsxcalc", &[&book, &computed]),
        "computed 9 formulas in 1 sheets\n"
    );
    assert_eq!(
        out("xlsx2csv", &[&computed]),
        "Total,171.79\nNet,144.35999999999999\nTax,27.43\nDiscount,7.6\nItem,Units,Price,Amount\nBolt,120,0.35,42\nNut,300,0.1,30\nGear,4,19.99,79.96\nDue,2027-01-16\nWords,large order of 3 items\n"
    );
    // A chain of 20,000 formulas, each of the one below it, is no deeper
    // for the program than a short one.
    let mut chain = String::new();
    for row in 1..20_000 {
        chain.push_str(&format!("=A{}+1\n", row + 1));
    }
    chain.push_str("1\n");
    std::fs::write(path("Chain.csv"), chain).expect("write");
    out("csv2xlsx", &["--formulas", &book, &path("Chain.csv")]);
    assert_eq!(
        out("xlsxcalc", &[&book, &computed]),
        "computed 19999 formulas in 1 sheets\n"
    );
    assert!(out("xlsx2csv", &[&computed]).starts_with("20000\n19999\n"));
    std::fs::remove_dir_all(&dir).expect("remove");
}

#[test]
fn results_are_those_excel_gave() {
    // What Excel for the web computed on 17 December 2026 where it is not
    // what LibreOffice computes, or was not what this program computed:
    // the last addition of a formula alone is taken for 0, `INT` rounds by
    // 15 digits and `MOD` does not, a number is written in full up to 20
    // characters and read in 15 digits, February 1900 has 29 days, an odd
    // root of a negative number is a number, a text among the arguments of
    // `AND` is passed over, and `YEARFRAC` counts 31 days from the end of
    // a February to a 31st. Column B holds 1 to 4 for `LARGE` and `SMALL`.
    let dir = scratch("excel");
    let path = |name: &str| dir.join(name).to_str().expect("path").to_string();
    std::fs::write(
        path("E.csv"),
        "\"=INT((0.1+0.7)*10)\",1\n\"=(0.1+0.2-0.3)=0\",2\n\"=0.1+0.2-0.3=0\",3\n\"=0.1+0.2-0.3\",4\n\"=((0.1+0.2-0.3)*1E+17)&\"\"\"\"\"\n\"=SUM(0.1,0.2,-0.3)=0\"\n\"=IF(0.3-(0.1+0.2)=0,\"\"z\"\",\"\"nz\"\")\"\n\"=10^15&\"\"\"\"\"\n\"=123456789012345678&\"\"\"\"\"\n\"=DATE(1900,2,29)+0\"\n\"=DATE(1900,2,30)+0\"\n\"=DATE(1900,1,60)+0\"\n\"=DATE(1900,3,0)+0\"\n\"=DATE(1900,3,1)+0\"\n\"=(-8)^(1/3)\"\n\"=POWER(-8,1/3)\"\n\"=(-27)^(1/3)\"\n\"=(-8)^-(1/3)\"\n\"=(-8)^0.2&\"\"\"\"\"\n\"=ISERROR((-8)^(2/3))\"\n\"=ISERROR((-8)^0.5)\"\n\"=ISERROR((-32)^0.6)\"\n\"=ISERROR((-8)^(1/3+0.0000000001))\"\n\"=MOD(0.3,0.1)&\"\"\"\"\"\n\"=MOD(0.57*100,1)&\"\"\"\"\"\n\"=MOD(-0.3,0.1)&\"\"\"\"\"\n\"=AND(\"\"x\"\",1)\"\n\"=AND(\"\"x\"\",0)\"\n\"=OR(\"\"x\"\",0)\"\n\"=ISERROR(AND(\"\"x\"\"))\"\n\"=ISERROR(OR(\"\"x\"\"))\"\n\"=FIND(\"\"\"\",\"\"abc\"\",4)\"\n\"=ISERROR(FIND(\"\"\"\",\"\"abc\"\",5))\"\n\"=ISERROR(TIME(0,0,86400))\"\n\"=ISERROR(TIME(0,0,32768))\"\n\"=ISERROR(TIME(0,32768,0))\"\n\"=TIME(24,0,0)\"\n\"=ROUND(YEARFRAC(DATE(2024,2,29),DATE(2024,3,31),0)*360,6)\"\n\"=ROUND(YEARFRAC(DATE(2023,2,28),DATE(2023,3,31),0)*360,6)\"\n\"=ROUND(YEARFRAC(DATE(2024,2,29),DATE(2024,3,30),0)*360,6)\"\n\"=ROUND(YEARFRAC(DATE(2024,2,29),DATE(2024,5,31),0)*360,6)\"\n\"=INT(0.3/0.1)\"\n\"=INT(0.57*100)\"\n\"=INT(1.15*100)\"\n\"=INT(8-1E-14)\"\n\"=INT(8-2E-15)\"\n\"=INT(-(0.1+0.7)*10)\"\n\"=TRUNC(0.3/0.1)\"\n\"=FLOOR(0.3/0.1,1)\"\n\"=1E+19&\"\"\"\"\"\n\"=1.5E+19&\"\"\"\"\"\n\"=1E+20&\"\"\"\"\"\n\"=123456789012345678901&\"\"\"\"\"\n\"=12345678901234567890&\"\"\"\"\"\n\"=1E+16&\"\"\"\"\"\n\"=-1E+19&\"\"\"\"\"\n\"=(1E+19+1E+5)&\"\"\"\"\"\n\"=1234567890123456789.5&\"\"\"\"\"\n\"=123456789.123456789&\"\"\"\"\"\n\"=0.0000000001&\"\"\"\"\"\n\"=1.5E-12&\"\"\"\"\"\n\"=0.000000000000000001&\"\"\"\"\"\n\"=0.000000001&\"\"\"\"\"\n\"=0.00000001234&\"\"\"\"\"\n\"=0.0000001234567890123&\"\"\"\"\"\n\"=0.000123456789012345&\"\"\"\"\"\n\"=0.0000123456789012345&\"\"\"\"\"\n\"=0.000001234567890123&\"\"\"\"\"\n\"=0.00000000123456789&\"\"\"\"\"\n\"=0.000000001234567890123&\"\"\"\"\"\n\"=0.00000001234567890123&\"\"\"\"\"\n\"=0.000000123456789012&\"\"\"\"\"\n\"=0.001234567890123456&\"\"\"\"\"\n\"=-0.000123456789012345&\"\"\"\"\"\n\"=LARGE(B1:B4,1.5)\"\n\"=SMALL(B1:B4,1.5)\"\n\"=SMALL(B1:B4,1.9)\"\n\"=ISERROR(9E+307*10)\"\n\"=IFS(FALSE,1,TRUE,2)\"\n",
    )
    .expect("write");
    let (book, computed) = (path("book.xlsx"), path("computed.xlsx"));
    out("csv2xlsx", &["--formulas", &book, &path("E.csv")]);
    assert_eq!(
        out("xlsxcalc", &[&book, &computed]),
        "computed 79 formulas in 1 sheets\n"
    );
    let (got, wanted) = (
        out("xlsx2csv", &[&computed]),
        "8,1\nFALSE,2\nFALSE,3\n0,4\n5.55111512312578\nTRUE\nnz\n1000000000000000\n123456789012345000\n60\n61\n60\n60\n61\n-2\n-2\n-3\n-0.5\n-1.5157165665104\nTRUE\nTRUE\nTRUE\nTRUE\n0.1\n0.999999999999993\n2.77555756156289E-17\nTRUE\nFALSE\nFALSE\nTRUE\nTRUE\n4\nTRUE\nTRUE\nTRUE\nTRUE\n0\n31\n31\n30\n91\n3\n57\n115\n7\n8\n-8\n3\n3\n10000000000000000000\n15000000000000000000\n1E+20\n1.23456789012345E+20\n12345678901234500000\n10000000000000000\n-10000000000000000000\n10000000000000100000\n1234567890123450000\n123456789.123456\n0.0000000001\n0.0000000000015\n0.000000000000000001\n0.000000001\n0.00000001234\n1.234567890123E-07\n0.000123456789012345\n1.23456789012345E-05\n0.000001234567890123\n0.00000000123456789\n1.234567890123E-09\n1.234567890123E-08\n0.000000123456789012\n0.00123456789012345\n-0.000123456789012345\n3\n1\n1\nTRUE\n2\n",
    );
    for (line, (got, wanted)) in got.lines().zip(wanted.lines()).enumerate() {
        assert_eq!(got, wanted, "row {}", line + 1);
    }
    assert_eq!(got.lines().count(), wanted.lines().count());
    // A newer function is written with the prefix a file needs: without
    // it Excel shows #NAME?.
    assert_eq!(
        guest_office::formula::prefixed(b"IF(A1=\"IFS(\",IFS(B1,1),_xlfn.IFNA(C1,2))"),
        b"IF(A1=\"IFS(\",_xlfn.IFS(B1,1),_xlfn.IFNA(C1,2))"
    );
}

#[test]
fn libreoffice_is_computed_as_libreoffice_computes() {
    // `libreoffice-rules.xlsx` holds 840 formulas as LibreOffice 26 computed
    // them, among them every one in which it is known not to be Excel: a
    // truth is the number 1, a day is a day of the calendar also before
    // March 1900, every sum of nearly opposite numbers is 0, an argument a
    // function does not take is #VALUE!. With `--as libreoffice` all the
    // results computed are the file's; by Excel's rules, which are the
    // default also for this file, 168 are not.
    let book = data("libreoffice-rules.xlsx");
    let said = out(
        "xlsxcalc",
        &[
            "--check",
            &book,
            "--as",
            "libreoffice",
            "--date",
            "2026-12-17",
        ],
    );
    assert!(
        said.starts_with(
            "checked 787 formulas in 1 sheets by the rules of LibreOffice: all as the file has them\nnot computed: 53 formulas"
        ),
        "{said}"
    );
    let done = run("xlsxcalc", &["--check", &book, "--date", "2026-12-17"]);
    let said = String::from_utf8_lossy(&done.stdout);
    assert!(!done.status.success());
    assert!(
        said.starts_with(
            "LibreOffice wrote this workbook; the results are Excel's (--as libreoffice for LibreOffice's)\nchecked 821 formulas in 1 sheets: 168 differ from the file\n"
        ),
        "{said}"
    );
    // The same formulas give other results by the two rules.
    let dir = scratch("libre");
    let path = |name: &str| dir.join(name).to_str().expect("path").to_string();
    std::fs::write(
        path("F.csv"),
        "=TRUE=1\n\"=DATE(1900,1,1)\"\n=(0.1+0.2-0.3)=0\n\"=MOD(0.3,0.1)=0\"\n=TRUE&\"\"\n",
    )
    .expect("write");
    let (book, computed) = (path("book.xlsx"), path("computed.xlsx"));
    out("csv2xlsx", &["--formulas", &book, &path("F.csv")]);
    assert_eq!(
        out("xlsxcalc", &[&book, &computed]),
        "computed 5 formulas in 1 sheets\n"
    );
    assert_eq!(
        out("xlsx2csv", &[&computed]),
        "FALSE\n1\nFALSE\nFALSE\nTRUE\n"
    );
    assert_eq!(
        out("xlsxcalc", &[&book, &computed, "--as", "libreoffice"]),
        "computed 5 formulas in 1 sheets by the rules of LibreOffice\n"
    );
    assert_eq!(out("xlsx2csv", &[&computed]), "TRUE\n2\nTRUE\nTRUE\n1\n");
    assert!(
        !run("xlsxcalc", &[&book, &computed, "--as", "word"])
            .status
            .success()
    );
}
