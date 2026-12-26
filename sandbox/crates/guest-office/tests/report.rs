//! Runs `md2docx` on reports with pictures and charts and reads what it
//! wrote back (contract 04).

use std::path::PathBuf;
use std::process::{Command, Output};

use guest_office::{find, zip};

fn data(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/data")
        .join(name)
}

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("guest-office-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("directory");
    dir
}

fn md2docx(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_md2docx"))
        .args(args)
        .output()
        .expect("run")
}

fn text(file: &str) -> String {
    let out = Command::new(env!("CARGO_BIN_EXE_docx2txt"))
        .arg(file)
        .output()
        .expect("run");
    assert!(out.status.success());
    String::from_utf8(out.stdout).expect("text")
}

fn part(archive: &[u8], name: &str) -> Option<String> {
    let members = zip::members(archive).expect("archive");
    let bytes = find(&members, name)?.bytes(32 << 20).expect("part");
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

/// Every relationship of the document leads to a part, and every part has
/// a content type.
fn whole(archive: &[u8]) {
    let members = zip::members(archive).expect("archive");
    let links = part(archive, "word/_rels/document.xml.rels").expect("relationships");
    let types = part(archive, "[Content_Types].xml").expect("types");
    for link in links.split("<Relationship ").skip(1) {
        if link.contains("TargetMode=\"External\"") {
            continue;
        }
        let target = link.split("Target=\"").nth(1).expect("target");
        let target = format!("word/{}", target.split('"').next().expect("target"));
        assert!(find(&members, &target).is_some(), "{target}");
    }
    for member in &members {
        let name = String::from_utf8_lossy(member.name);
        let ending = name.rsplit('.').next().expect("ending");
        assert!(
            types.contains(&format!("PartName=\"/{name}\""))
                || types.contains(&format!("Extension=\"{ending}\"")),
            "{name}"
        );
    }
}

/// The figures of the chart `n` of the folder `folder` (`word`, `ppt`), as
/// `xlsx2csv` reads them from the workbook the chart leads to (step R3).
fn chart_book(archive: &[u8], folder: &str, n: usize, dir: &std::path::Path) -> String {
    let chart = part(archive, &format!("{folder}/charts/chart{n}.xml")).expect("chart");
    assert!(
        chart.contains(
            "</c:chart><c:externalData r:id=\"rId1\"><c:autoUpdate val=\"0\"/></c:externalData></c:chartSpace>"
        ),
        "{chart}"
    );
    let links = part(archive, &format!("{folder}/charts/_rels/chart{n}.xml.rels")).expect("links");
    let target = links
        .split("Target=\"../")
        .nth(1)
        .and_then(|rest| rest.split('"').next())
        .expect("target");
    assert!(links.contains("Id=\"rId1\"") && links.contains("/relationships/package\""));
    let types = part(archive, "[Content_Types].xml").expect("types");
    assert!(types.contains(&format!(
        "<Override PartName=\"/{folder}/{target}\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.sheet\"/>"
    )));
    let members = zip::members(archive).expect("archive");
    let book = find(&members, &format!("{folder}/{target}"))
        .expect("workbook")
        .bytes(1 << 20)
        .expect("bytes");
    let file = dir.join(format!("{folder}-book{n}.xlsx"));
    std::fs::write(&file, book).expect("write");
    let out = Command::new(env!("CARGO_BIN_EXE_xlsx2csv"))
        .arg(&file)
        .output()
        .expect("run");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).expect("text")
}

const REPORT: &str = "% Report

# Figures

| Region | Units |
|---|---|
| North | 120 |

```chart column; x=A; y=B,C; line=C; right=C; labels; caption=Units & revenue
Region,Units,Revenue
North,120,2400
\"South, far\",300,6100
```

![The *site*](photo.jpg)

![](logo.png){width=4cm}

![The mark again](logo.png){width = 20 mm}

```chart pie; y=B; noheader; size=9x7
North,120
South,300
```

```chart scatter; x=A; y=B; trend; fit=poly2; equation; errors=10%; caption=A curve
Units,Revenue
45,900
120,2400
300,6100
```

```
chart is no chart here
```
";

#[test]
fn a_report_has_its_pictures_charts_and_captions() {
    let dir = scratch("report");
    let path = |name: &str| dir.join(name).to_str().expect("path").to_string();
    for name in ["photo.jpg", "logo.png"] {
        std::fs::copy(data(name), dir.join(name)).expect("copy");
    }
    std::fs::write(path("report.md"), REPORT).expect("write");
    let said = md2docx(&[&path("report.md"), &path("report.docx")]);
    assert_eq!(
        String::from_utf8_lossy(&said.stdout),
        "wrote 18 paragraphs, 3 pictures and 3 charts\n",
        "{}",
        String::from_utf8_lossy(&said.stderr)
    );
    let bytes = std::fs::read(path("report.docx")).expect("read");
    whole(&bytes);
    let read = text(&path("report.docx"));
    for line in [
        "Figure 1: Units & revenue",
        "Figure 2: The site",
        "Figure 3: The mark again",
        "Figure 4: A curve",
        "chart is no chart here",
    ] {
        assert!(read.lines().any(|l| l == line), "{line}\n{read}");
    }
    let document = part(&bytes, "word/document.xml").expect("document");
    assert!(document.contains(
        "xmlns:wp=\"http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing\""
    ));
    assert_eq!(document.matches("<pic:pic ").count(), 3);
    assert_eq!(document.matches("<c:chart ").count(), 3);
    assert_eq!(document.matches("<wp:docPr id=").count(), 6);
    // A width asked for, and the height that follows from it; a picture
    // wider than the text is as wide as the text.
    assert!(
        document.contains("<wp:extent cx=\"1440000\" cy=\"1080000\"/>"),
        "{document}"
    );
    assert!(document.contains("<wp:extent cx=\"720000\" cy=\"540000\"/>"));
    assert!(
        document.contains("<wp:extent cx=\"5731510\" cy=\"3223974\"/>"),
        "{document}"
    );
    assert!(document.contains("<wp:extent cx=\"3240000\" cy=\"2520000\"/>"));
    // A caption keeps its picture on its page and has the type of the text.
    assert!(document.contains("<w:keepNext/><w:jc w:val=\"center\"/>"));
    assert!(
        document
            .contains("<w:instrText xml:space=\"preserve\"> SEQ Figure \\* ARABIC </w:instrText>")
    );
    assert!(document.contains("<w:rPr><w:i/></w:rPr><w:t xml:space=\"preserve\">site</w:t>"));
    // The picture named twice is in the file once, and as it was.
    let members = zip::members(&bytes).expect("archive");
    let media: Vec<_> = members
        .iter()
        .filter(|m| m.name.starts_with(b"word/media/"))
        .collect();
    assert_eq!(media.len(), 2);
    assert_eq!(
        find(&members, "word/media/image2.png")
            .expect("picture")
            .bytes(1 << 20)
            .expect("bytes"),
        std::fs::read(data("logo.png")).expect("read")
    );
    assert!(
        part(&bytes, "[Content_Types].xml")
            .expect("types")
            .contains("<Default Extension=\"jpeg\" ContentType=\"image/jpeg\"/>")
    );
    // A chart holds its values, also a name with a comma in it.
    let chart = part(&bytes, "word/charts/chart1.xml").expect("chart");
    assert!(chart.contains("<c:f>'Sheet1'!$A$2:$A$3</c:f><c:strCache><c:ptCount val=\"2\"/><c:pt idx=\"0\"><c:v>North</c:v></c:pt><c:pt idx=\"1\"><c:v>South, far</c:v></c:pt></c:strCache>"), "{chart}");
    assert!(chart.contains("<c:pt idx=\"1\"><c:v>6100</c:v></c:pt></c:numCache>"));
    assert!(chart.contains("<c:lineChart>") && chart.contains("<c:crosses val=\"max\"/>"));
    let chart = part(&bytes, "word/charts/chart2.xml").expect("chart");
    assert!(
        chart.contains("<c:f>'Sheet1'!$B$1:$B$2</c:f><c:numCache>") && !chart.contains("<c:tx>"),
        "{chart}"
    );
    assert!(
        part(&bytes, "word/charts/chart3.xml")
            .expect("chart")
            .contains("<c:trendlineType val=\"poly\"/>")
    );
    assert!(
        part(&bytes, "word/styles.xml")
            .expect("styles")
            .contains("w:styleId=\"Caption\"")
    );
    // Each chart leads to a workbook of its figures, which Word edits.
    assert_eq!(
        chart_book(&bytes, "word", 1, &dir),
        "Region,Units,Revenue\nNorth,120,2400\n\"South, far\",300,6100\n"
    );
    assert_eq!(
        chart_book(&bytes, "word", 2, &dir),
        "North,120\nSouth,300\n"
    );
    assert_eq!(
        chart_book(&bytes, "word", 3, &dir),
        "Units,Revenue\n45,900\n120,2400\n300,6100\n"
    );

    // Without numbers.
    let said = md2docx(&[
        "--no-caption-numbers",
        &path("report.md"),
        &path("plain.docx"),
    ]);
    assert!(said.status.success());
    let read = text(&path("plain.docx"));
    assert!(
        read.lines().any(|l| l == "The site") && !read.contains("Figure 1"),
        "{read}"
    );

    // A document without any of this is as it was before: no word of it.
    std::fs::write(
        path("old.md"),
        "# Old\n\nText with ![no](picture) in a line.\n",
    )
    .expect("write");
    assert!(
        md2docx(&[&path("old.md"), &path("old.docx")])
            .status
            .success()
    );
    let bytes = std::fs::read(path("old.docx")).expect("read");
    let document = part(&bytes, "word/document.xml").expect("document");
    assert!(
        !document.contains("wp") && document.contains("Text with !"),
        "{document}"
    );
    assert!(
        !part(&bytes, "word/styles.xml")
            .expect("styles")
            .contains("Caption")
    );
    assert!(
        !part(&bytes, "[Content_Types].xml")
            .expect("types")
            .contains("png")
    );
}

#[test]
fn what_is_no_picture_and_no_chart_is_refused_by_name() {
    let dir = scratch("refused");
    let path = |name: &str| dir.join(name).to_str().expect("path").to_string();
    std::fs::copy(data("logo.png"), dir.join("logo.png")).expect("copy");
    let logo = std::fs::read(data("logo.png")).expect("read");
    std::fs::write(path("cut.png"), &logo[..20]).expect("write");
    std::fs::write(path("anim.gif"), b"GIF89a\x01\0\x01\0").expect("write");
    let mut large = logo.clone();
    large.resize((4 << 20) + 1, 0);
    std::fs::write(path("large.png"), &large).expect("write");
    let refused = |markdown: &str, wanted: &str| {
        std::fs::write(path("no.md"), markdown).expect("write");
        let _ = std::fs::remove_file(path("no.docx"));
        let said = md2docx(&[&path("no.md"), &path("no.docx")]);
        let error = String::from_utf8_lossy(&said.stderr).into_owned();
        assert_eq!(said.status.code(), Some(1), "{markdown}\n{error}");
        assert!(error.contains(wanted), "{markdown}\n{error}");
        assert!(!dir.join("no.docx").exists(), "{markdown}");
    };
    refused(
        "text\n\n![a](anim.gif)\n",
        "line 3: anim.gif is not a PNG or a JPEG",
    );
    refused("![a](cut.png)\n", "cut.png is not a PNG or a JPEG");
    refused("![a](none.png)\n", "line 1: none.png: ");
    refused("![a](large.png)\n", "a picture may have 4 MiB");
    refused("![a](logo.png){height=3cm}\n", "it is {width=12cm}");
    refused("![a](logo.png){width=wide}\n", "it is {width=12cm}");
    let chart = |spec: &str, csv: &str| format!("# T\n\n```chart {spec}\n{csv}```\n");
    refused(
        &chart("column; y=B; at=H2", "a,b\n1,2\n"),
        "the chart of line 3: at= is said of a chart on a sheet",
    );
    refused(
        &chart("column; y=B; rows=2:3", "a,b\n1,2\n"),
        "rows= is said of a chart on a sheet",
    );
    refused(
        &chart("column; x=A; y=D", "a,b\n1,2\n"),
        "names column 4 and its figures have 2 columns",
    );
    refused(&chart("column; y=B", "a,b\n"), "a chart needs its figures");
    refused(&chart("column; y=B", ""), "a chart needs its figures");
    refused(&chart("rings; y=B", "a,b\n1,2\n"), "the chart of line 3: ");
    refused(
        &chart("column; y=B; size=1x900", "a,b\n1,2\n"),
        "as size=14x8 is",
    );
    refused(&chart("pie; y=B; errors=5", "a,b\n1,2\n"), "errors= is for");
    let many: String = (0..33)
        .map(|_| chart("column; y=B", "a,b\n1,2\n"))
        .collect();
    refused(&many, "more than 32 charts");
    let long: String = (0..2002).map(|n| format!("{n},{n}\n")).collect();
    refused(
        &chart("line; y=B", &long),
        "a chart of more than 2000 lines",
    );

    // Changed pictures and chart blocks: an error or a file, never a crash.
    let mut seed = 12345u32;
    let mut next = |below: usize| {
        seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
        (seed >> 8) as usize % below
    };
    let photo = std::fs::read(data("photo.jpg")).expect("read");
    for round in 0..300 {
        let mut picture = if round % 2 == 0 {
            logo.clone()
        } else {
            photo.clone()
        };
        for _ in 0..1 + next(4) {
            let at = next(picture.len().min(600));
            match next(3) {
                0 => picture[at] = next(256) as u8,
                1 => picture.truncate(at.max(1)),
                _ => {
                    picture.insert(at, 0xFF);
                }
            }
        }
        std::fs::write(path("odd.png"), &picture).expect("write");
        let mut markdown = REPORT.replace("photo.jpg", "odd.png").into_bytes();
        for _ in 0..next(4) {
            let at = next(markdown.len());
            match next(3) {
                0 => markdown[at] = b";=,x`\n{}!|"[next(10)],
                1 => {
                    markdown.remove(at);
                }
                _ => markdown.insert(at, b'`'),
            }
        }
        std::fs::write(path("odd.md"), &markdown).expect("write");
        let said = md2docx(&[&path("odd.md"), &path("odd.docx")]);
        assert!(
            matches!(said.status.code(), Some(0 | 1)),
            "round {round}: {said:?}"
        );
    }
}

#[test]
fn tables_have_a_look_and_the_document_a_list_of_headings_a_header_and_a_footer() {
    let dir = scratch("looks");
    let path = |name: &str| dir.join(name).to_str().expect("path").to_string();
    let markdown = "% Report

[[toc]]

# One *first*

{table: style=bands; header; widths=3,1; caption=Sales & more}
| Item | Units |
|---|---|
| A | 1,200 |
| B | 30% |
| C | |

## Two

{table: style=plain; align=l,c}
| Name | Mark |
| Alpha | 7 |

{table: style=grid}

| not | directly |

#### Four deep

{table: colour=red}
";
    std::fs::write(path("looks.md"), markdown).expect("write");
    let said = md2docx(&[
        "--header",
        "Report & co",
        "--footer",
        "Page {page} of {pages}",
        "--landscape",
        "--margins",
        "2cm",
        &path("looks.md"),
        &path("looks.docx"),
    ]);
    assert!(
        said.status.success(),
        "{}",
        String::from_utf8_lossy(&said.stderr)
    );
    let bytes = std::fs::read(path("looks.docx")).expect("read");
    whole(&bytes);
    let document = part(&bytes, "word/document.xml").expect("document");
    // The page on its side, with margins of two centimetres.
    assert!(document.contains("<w:sectPr><w:headerReference w:type=\"default\" r:id=\"rIdHeader\"/><w:footerReference w:type=\"default\" r:id=\"rIdFooter\"/><w:pgSz w:w=\"16838\" w:h=\"11906\" w:orient=\"landscape\"/><w:pgMar w:top=\"1134\" w:right=\"1134\" w:bottom=\"1134\" w:left=\"1134\" w:header=\"567\" w:footer=\"567\" w:gutter=\"0\"/></w:sectPr>"), "{document}");
    // The list of headings: to the third level, without their marks.
    assert!(document.contains("<w:pStyle w:val=\"TOC1\"/></w:pPr><w:r><w:fldChar w:fldCharType=\"begin\" w:dirty=\"true\"/></w:r><w:r><w:instrText xml:space=\"preserve\"> TOC \\o \"1-3\" \\h \\z \\u </w:instrText></w:r><w:r><w:fldChar w:fldCharType=\"separate\"/></w:r><w:r><w:t xml:space=\"preserve\">One first</w:t></w:r></w:p><w:p><w:pPr><w:pStyle w:val=\"TOC2\"/></w:pPr><w:r><w:t xml:space=\"preserve\">Two</w:t></w:r><w:r><w:fldChar w:fldCharType=\"end\"/></w:r></w:p>"), "{document}");
    // A table with bands: its caption over it, widths, a shaded header
    // that repeats, numbers at the right under their header.
    assert!(document.contains("<w:pStyle w:val=\"Caption\"/><w:keepNext/></w:pPr><w:r><w:t xml:space=\"preserve\">Table </w:t></w:r>"));
    assert!(
        document
            .contains("<w:tbl><w:tblPr><w:tblW w:w=\"5000\" w:type=\"pct\"/><w:tblBorders><w:top "),
        "{document}"
    );
    assert!(document.contains("<w:tblLayout w:type=\"fixed\"/></w:tblPr><w:tblGrid><w:gridCol w:w=\"10928\"/><w:gridCol w:w=\"3643\"/></w:tblGrid><w:tr><w:trPr><w:tblHeader/></w:trPr><w:tc><w:tcPr><w:tcW w:w=\"10928\" w:type=\"dxa\"/><w:shd w:val=\"clear\" w:color=\"auto\" w:fill=\"D9E2F3\"/></w:tcPr>"), "{document}");
    assert_eq!(document.matches("w:fill=\"F2F2F2\"").count(), 2);
    assert_eq!(
        document
            .matches("<w:spacing w:after=\"0\"/><w:jc w:val=\"right\"/>")
            .count(),
        4
    );
    assert_eq!(
        document
            .matches("<w:spacing w:after=\"0\"/><w:jc w:val=\"center\"/>")
            .count(),
        2
    );
    // A line that no table follows, and one that says what is not known
    // where no table follows, are text.
    let read = text(&path("looks.docx"));
    for line in [
        "Table 1: Sales & more",
        "{table: style=grid}",
        "{table: colour=red}",
        "| not | directly |",
    ] {
        assert!(read.lines().any(|l| l == line), "{line}\n{read}");
    }
    assert_eq!(
        part(&bytes, "word/header1.xml")
            .expect("header")
            .split("<w:p>")
            .nth(1)
            .expect("paragraph"),
        "<w:pPr><w:pStyle w:val=\"Header\"/></w:pPr><w:r><w:t xml:space=\"preserve\">Report &amp; co</w:t></w:r></w:p></w:hdr>"
    );
    let footer = part(&bytes, "word/footer1.xml").expect("footer");
    assert!(footer.contains("<w:t xml:space=\"preserve\">Page </w:t></w:r><w:r><w:fldChar w:fldCharType=\"begin\"/></w:r><w:r><w:instrText xml:space=\"preserve\"> PAGE </w:instrText>") && footer.contains("<w:t xml:space=\"preserve\"> of </w:t>") && footer.contains(" NUMPAGES "), "{footer}");
    let styles = part(&bytes, "word/styles.xml").expect("styles");
    assert!(
        styles.contains("w:styleId=\"TOC3\"")
            && styles.contains("w:styleId=\"Header\"")
            && styles.contains("<w:tab w:val=\"right\" w:leader=\"dot\" w:pos=\"14570\"/>")
    );

    // The footer of --page-numbers is what it was.
    std::fs::write(path("old.md"), "# Old\n\n| a | b |\n|---|---|\n| 1 | 2 |\n").expect("write");
    assert!(
        md2docx(&["--page-numbers", &path("old.md"), &path("old.docx")])
            .status
            .success()
    );
    let bytes = std::fs::read(path("old.docx")).expect("read");
    assert!(part(&bytes, "word/footer1.xml").expect("footer").ends_with("<w:ftr xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\"><w:p><w:pPr><w:pStyle w:val=\"Footer\"/></w:pPr><w:r><w:fldChar w:fldCharType=\"begin\"/></w:r><w:r><w:instrText xml:space=\"preserve\"> PAGE </w:instrText></w:r><w:r><w:fldChar w:fldCharType=\"separate\"/></w:r><w:r><w:t>1</w:t></w:r><w:r><w:fldChar w:fldCharType=\"end\"/></w:r></w:p></w:ftr>"));
    let document = part(&bytes, "word/document.xml").expect("document");
    assert!(document.contains("<w:tbl><w:tblPr><w:tblStyle w:val=\"TableGrid\"/><w:tblW w:w=\"5000\" w:type=\"pct\"/></w:tblPr><w:tblGrid><w:gridCol w:w=\"4500\"/>") && !document.contains("w:jc"), "{document}");
    assert!(document.ends_with("<w:sectPr><w:footerReference w:type=\"default\" r:id=\"rIdFooter\"/><w:pgSz w:w=\"11906\" w:h=\"16838\"/><w:pgMar w:top=\"1440\" w:right=\"1440\" w:bottom=\"1440\" w:left=\"1440\" w:header=\"708\" w:footer=\"708\" w:gutter=\"0\"/></w:sectPr></w:body></w:document>"));

    // Refused.
    for (args, markdown, wanted) in [
        (
            &["--page-numbers", "--footer", "x"][..],
            "text\n",
            "say one of the two",
        ),
        (&["--margins", "9cm"], "text\n", "--margins takes a width"),
        (&["--margins", "wide"], "text\n", "--margins takes a width"),
        (&["--paper", "a3"], "text\n", "--paper takes a4 or letter"),
        (
            &[],
            "{table: colour=red}\n| a |\n",
            "line 1: \"colour=red\" is not said of a table",
        ),
        (&[], "{table: widths=a,b}\n| a |\n", "as widths=4,2,2 is"),
        (&[], "{table: align=up}\n| a |\n", "as align=l,r,r is"),
    ] {
        std::fs::write(path("no.md"), markdown).expect("write");
        let said = md2docx(&[args, &[&path("no.md"), &path("no.docx")]].concat());
        let error = String::from_utf8_lossy(&said.stderr).into_owned();
        assert!(
            !said.status.success() && error.contains(wanted),
            "{markdown}: {error}"
        );
    }
}

#[test]
fn a_presentation_has_its_pictures_and_charts_on_its_slides() {
    let dir = scratch("slides");
    let path = |name: &str| dir.join(name).to_str().expect("path").to_string();
    for name in ["logo.png", "photo.jpg"] {
        std::fs::copy(data(name), dir.join(name)).expect("copy");
    }
    let markdown = "% Review

![Not on the cover](logo.png)

# Beside a text

- One

```chart column; x=A; y=B; caption=Units & more; size=10x5
Region,Units
North,120
South,300
```

# Four

![](logo.png)

![Two](photo.jpg){width=2cm}

![](logo.png)

```chart pie; x=A; y=B; noheader
North,120
South,300
```
";
    std::fs::write(path("deck.md"), markdown).expect("write");
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_md2pptx"))
            .args(args)
            .output()
            .expect("run")
    };
    let said = run(&[&path("deck.md"), &path("deck.pptx")]);
    assert!(
        said.status.success(),
        "{}",
        String::from_utf8_lossy(&said.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&said.stdout),
        "wrote 4 slides, 4 pictures and 2 charts\n"
    );
    let bytes = std::fs::read(path("deck.pptx")).expect("read");
    let members = zip::members(&bytes).expect("archive");
    let types = part(&bytes, "[Content_Types].xml").expect("types");
    assert!(
        types.contains("<Default Extension=\"png\" ContentType=\"image/png\"/>")
            && types.contains("<Default Extension=\"jpeg\" ContentType=\"image/jpeg\"/>")
            && types.contains("/ppt/charts/chart2.xml"),
        "{types}"
    );
    assert_eq!(
        chart_book(&bytes, "ppt", 1, &dir),
        "Region,Units\nNorth,120\nSouth,300\n"
    );
    assert_eq!(chart_book(&bytes, "ppt", 2, &dir), "North,120\nSouth,300\n");
    // The pictures are in the file once, as they were.
    assert_eq!(
        members
            .iter()
            .filter(|m| m.name.starts_with(b"ppt/media/"))
            .count(),
        2
    );
    assert_eq!(
        find(&members, "ppt/media/image1.png")
            .expect("picture")
            .bytes(1 << 20)
            .expect("bytes"),
        std::fs::read(data("logo.png")).expect("read")
    );
    // Every slide leads to parts that are there.
    for n in 1..=4 {
        let links = part(&bytes, &format!("ppt/slides/_rels/slide{n}.xml.rels")).expect("links");
        for link in links.split("Target=\"../").skip(1) {
            let target = format!("ppt/{}", link.split('"').next().expect("target"));
            assert!(find(&members, &target).is_some(), "{target}");
        }
    }
    // The cover is left alone: its picture is a slide of its own.
    assert!(
        !part(&bytes, "ppt/slides/slide1.xml")
            .expect("slide")
            .contains("<p:pic>")
    );
    assert!(
        part(&bytes, "ppt/slides/slide2.xml")
            .expect("slide")
            .contains("<a:blip r:embed=\"rIdImage1\"/>")
    );
    // A chart beside the text: the text has the left half, the chart the
    // right one over its caption.
    let slide = part(&bytes, "ppt/slides/slide3.xml").expect("slide");
    assert!(slide.contains("<a:xfrm><a:off x=\"609600\" y=\"1600200\"/><a:ext cx=\"5334000\" cy=\"4953000\"/></a:xfrm>"), "{slide}");
    assert!(slide.contains("<p:xfrm><a:off x=\"6248400\" y=\"1600200\"/><a:ext cx=\"5334000\" cy=\"4632960\"/></p:xfrm>") && slide.contains("r:id=\"rIdChart1\"") && slide.contains("<a:t>Units &amp; more</a:t>"), "{slide}");
    assert!(
        part(&bytes, "ppt/charts/chart1.xml")
            .expect("chart")
            .contains("<c:pt idx=\"1\"><c:v>300</c:v></c:pt>")
    );
    // Four in two rows of two; a picture keeps its shape, and a width
    // asked for is kept.
    let slide = part(&bytes, "ppt/slides/slide4.xml").expect("slide");
    assert_eq!(slide.matches("<p:pic>").count(), 3);
    assert_eq!(slide.matches("<p:graphicFrame>").count(), 1);
    assert!(
        slide.contains("<a:ext cx=\"3166533\" cy=\"2374900\"/>")
            && slide.contains("<a:ext cx=\"720000\" cy=\"405000\"/>"),
        "{slide}"
    );
    let links = part(&bytes, "ppt/slides/_rels/slide4.xml.rels").expect("links");
    assert_eq!(links.matches("rIdImage1\"").count(), 1);
    let read = Command::new(env!("CARGO_BIN_EXE_pptx2txt"))
        .arg(path("deck.pptx"))
        .output()
        .expect("run");
    let read = String::from_utf8_lossy(&read.stdout).into_owned();
    assert!(
        read.contains("## Beside a text\nOne\nUnits & more\n") && read.contains("Two"),
        "{read}"
    );

    // A presentation without them is what it was.
    std::fs::write(path("plain.md"), "# One\n\n- a\n\n```\ncode\n```\n").expect("write");
    let said = run(&[&path("plain.md"), &path("plain.pptx")]);
    assert_eq!(String::from_utf8_lossy(&said.stdout), "wrote 1 slides\n");
    let bytes = std::fs::read(path("plain.pptx")).expect("read");
    assert!(
        !part(&bytes, "[Content_Types].xml")
            .expect("types")
            .contains("image/")
    );

    // Refused, by line.
    std::fs::write(path("a.gif"), b"GIF89a").expect("write");
    for (markdown, wanted) in [
        (
            "# A\n\n![x](a.gif)\n",
            "line 3: a.gif is not a PNG or a JPEG",
        ),
        ("# A\n\n![x](none.png)\n", "line 3: none.png:"),
        (
            "# A\n\n![x](logo.png){height=3cm}\n",
            "line 3: {height=3cm} after the picture",
        ),
        (
            "# A\n\n```chart column; x=A; y=D\na,b\n1,2\n```\n",
            "the chart of line 3: the chart names column 4",
        ),
        (
            "# A\n\n```chart cake\na,b\n1,2\n```\n",
            "the chart of line 3:",
        ),
        (
            "# A\n\n![](logo.png)\n![](logo.png)\n![](logo.png)\n![](logo.png)\n![](logo.png)\n",
            "line 7: more than 4 pictures and charts on one slide",
        ),
    ] {
        std::fs::write(path("no.md"), markdown).expect("write");
        let said = run(&[&path("no.md"), &path("no.pptx")]);
        let error = String::from_utf8_lossy(&said.stderr).into_owned();
        assert!(
            !said.status.success() && error.contains(wanted),
            "{markdown}: {error}"
        );
        assert!(!dir.join("no.pptx").exists());
    }
}
