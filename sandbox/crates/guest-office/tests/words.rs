//! What a review found in the programs for Word and PowerPoint files, each
//! on a small document written here: the program is run, and what it wrote
//! is read back.

use std::path::PathBuf;
use std::process::{Command, Output, Stdio};

use guest_office::zip;

const W: &str = "xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\"";

fn run(program: &str, args: &[&str]) -> Output {
    let path = match program {
        "docx2txt" => env!("CARGO_BIN_EXE_docx2txt"),
        "docxfill" => env!("CARGO_BIN_EXE_docxfill"),
        "docxedit" => env!("CARGO_BIN_EXE_docxedit"),
        "md2docx" => env!("CARGO_BIN_EXE_md2docx"),
        _ => env!("CARGO_BIN_EXE_md2pptx"),
    };
    Command::new(path).args(args).output().expect("run")
}

/// What the program printed; it must have ended well.
fn out(program: &str, args: &[&str]) -> String {
    let done = run(program, args);
    assert!(
        done.status.success(),
        "{program}: {}",
        String::from_utf8_lossy(&done.stderr)
    );
    String::from_utf8(done.stdout).expect("text")
}

/// What the program said when it refused.
fn refused(program: &str, args: &[&str]) -> String {
    let done = run(program, args);
    assert_eq!(done.status.code(), Some(1), "{program} {args:?}");
    String::from_utf8(done.stderr).expect("text")
}

/// A folder for the files of the test `name`, and the path of a file in it.
fn scratch(name: &str) -> impl Fn(&str) -> String {
    let dir =
        std::env::temp_dir().join(format!("guest-office-words-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("directory");
    move |file: &str| -> String {
        let path: PathBuf = dir.join(file);
        path.to_str().expect("path").to_string()
    }
}

/// Writes a document whose body is `body`, with the parts `more` beside it.
fn document(path: &str, body: &str, more: &[(&str, &str)]) {
    let mut archive = zip::Writer::default();
    let whole = format!("<w:document {W}><w:body>{body}</w:body></w:document>");
    archive
        .add("word/document.xml", whole.as_bytes())
        .expect("member");
    for (name, content) in more {
        archive.add(name, content.as_bytes()).expect("member");
    }
    std::fs::write(path, archive.finish().expect("archive")).expect("write");
}

fn part(path: &str, name: &str) -> String {
    let archive = std::fs::read(path).expect("read");
    let members = zip::members(&archive).expect("archive");
    let member = members
        .iter()
        .find(|m| m.name == name.as_bytes())
        .unwrap_or_else(|| panic!("no {name}"));
    let bytes = member.bytes(64 << 20).expect("content");
    assert_eq!(zip::crc32(&bytes), member.checksum(), "{name}");
    String::from_utf8(bytes).expect("text")
}

fn paragraph(text: &str) -> String {
    format!("<w:p><w:r><w:t>{text}</w:t></w:r></w:p>")
}

/// Runs the program and goes away without reading what it prints, which is
/// more than a pipe holds: it must end without a crash.
fn unread(program: &str, args: &[&str]) {
    let path = match program {
        "docxfill" => env!("CARGO_BIN_EXE_docxfill"),
        _ => env!("CARGO_BIN_EXE_docxedit"),
    };
    let mut child = Command::new(path)
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("run");
    drop(child.stdout.take());
    let done = child.wait_with_output().expect("end");
    let said = String::from_utf8_lossy(&done.stderr);
    assert!(
        done.status.success() && said.is_empty(),
        "{program} {args:?}: {said}"
    );
}

#[test]
fn a_list_begins_with_the_number_its_use_says() {
    let file = scratch("starts");
    let level = |n: usize, text: &str| {
        format!(
            "<w:lvl w:ilvl=\"{n}\"><w:start w:val=\"1\"/><w:numFmt w:val=\"decimal\"/><w:lvlText w:val=\"{text}\"/></w:lvl>"
        )
    };
    let start = |n: usize, at: usize| {
        format!("<w:lvlOverride w:ilvl=\"{n}\"><w:startOverride w:val=\"{at}\"/></w:lvlOverride>")
    };
    let numbering = format!(
        "<w:numbering {W}><w:abstractNum w:abstractNumId=\"0\">{}{}</w:abstractNum>\
         <w:num w:numId=\"1\"><w:abstractNumId w:val=\"0\"/>{}{}</w:num>\
         <w:num w:numId=\"2\"><w:abstractNumId w:val=\"0\"/>{}{}</w:num>\
         <w:num w:numId=\"3\"><w:abstractNumId w:val=\"0\"/>{}</w:num></w:numbering>",
        level(0, "%1."),
        level(1, "%1.%2"),
        start(0, 1),
        start(1, 1),
        start(0, 1),
        start(1, 5),
        start(0, 0),
    );
    let item = |list: usize, level: usize, text: &str| {
        format!(
            "<w:p><w:pPr><w:numPr><w:ilvl w:val=\"{level}\"/><w:numId w:val=\"{list}\"/></w:numPr></w:pPr><w:r><w:t>{text}</w:t></w:r></w:p>"
        )
    };
    let body = [
        item(1, 1, "a"),
        item(2, 1, "b"),
        item(2, 0, "c"),
        item(2, 1, "d"),
        item(3, 0, "e"),
        item(3, 0, "f"),
    ]
    .concat();
    document(
        &file("in.docx"),
        &body,
        &[("word/numbering.xml", &numbering)],
    );
    assert_eq!(
        out("docx2txt", &[&file("in.docx")]),
        "1.1 a\n1.5 b\n1. c\n1.5 d\n0. e\n1. f\n"
    );
}

#[test]
fn nobody_reading_what_is_printed_is_no_crash() {
    let file = scratch("unread");
    let many: String = (0..6000)
        .map(|n| {
            paragraph(&format!(
                "paragraph {n} of the document, with {{{{a_key_of_the_template_{n}}}}}"
            ))
        })
        .collect();
    let styles: String = (0..6000)
        .map(|n| {
            format!(
                "<w:style w:type=\"paragraph\" w:styleId=\"S{n}\"><w:name w:val=\"A style of paragraphs, number {n}\"/></w:style>"
            )
        })
        .collect();
    let styles = format!("<w:styles {W}>{styles}</w:styles>");
    document(&file("in.docx"), &many, &[("word/styles.xml", &styles)]);
    assert!(out("docxedit", &["--list", &file("in.docx")]).len() > 1 << 17);
    assert!(out("docxedit", &["--styles", &file("in.docx")]).len() > 1 << 17);
    assert!(out("docxfill", &["--list", &file("in.docx")]).len() > 1 << 17);
    unread("docxedit", &["--list", &file("in.docx")]);
    unread("docxedit", &["--styles", &file("in.docx")]);
    unread("docxfill", &["--list", &file("in.docx")]);
}

#[test]
fn the_initials_of_a_comment_are_escaped() {
    let file = scratch("initials");
    document(&file("in.docx"), &paragraph("A clause."), &[]);
    for (author, initials) in [
        ("&Co", "&amp;"),
        ("<x>", "&lt;"),
        ("\"q\"", ""),
        ("ann", "A"),
    ] {
        let args = [
            &file("in.docx"),
            &file("out.docx"),
            "--author",
            author,
            "--comment",
            "1",
            "Is that so?",
        ];
        out("docxedit", &args);
        let comments = part(&file("out.docx"), "word/comments.xml");
        assert!(
            comments.contains(&format!(" w:initials=\"{initials}\">")),
            "{comments}"
        );
        let read = out("docx2txt", &["--comments", &file("out.docx")]);
        assert!(read.contains("Is that so?"), "{read}");
    }
}

#[test]
fn a_row_named_twice_is_deleted_once() {
    let file = scratch("row");
    let cell = |text: &str| format!("<w:tc>{}</w:tc>", paragraph(text));
    let row = |a: &str, b: &str| format!("<w:tr>{}{}</w:tr>", cell(a), cell(b));
    let table = |rows: &[String]| format!("<w:tbl>{}</w:tbl>", rows.concat());
    document(
        &file("two.docx"),
        &table(&[row("a", "b"), row("c", "d")]),
        &[],
    );
    let args = [
        &file("two.docx"),
        &file("out.docx"),
        "--delete-row",
        "1",
        "--delete-row",
        "2",
    ];
    let said = out("docxedit", &args);
    assert!(said.contains("rows deleted 1\n"), "{said}");
    assert_eq!(out("docx2txt", &[&file("out.docx")]), "| c | d |\n");
    // Both rows of a table are not.
    let args = [
        &file("two.docx"),
        &file("out.docx"),
        "--delete-row",
        "1",
        "--delete-row",
        "3",
    ];
    assert!(refused("docxedit", &args).contains("the only row"));

    document(
        &file("three.docx"),
        &table(&[row("a", "b"), row("c", "d"), row("e", "f")]),
        &[],
    );
    let args = [
        &file("three.docx"),
        &file("out.docx"),
        "--track",
        "--delete-row",
        "3",
        "--delete-row",
        "4",
    ];
    let said = out("docxedit", &args);
    assert!(said.contains("rows deleted 1,"), "{said}");
    assert_eq!(
        out("docx2txt", &[&file("out.docx")]),
        "| a | b |\n| e | f |\n"
    );
}

#[test]
fn the_text_of_an_item_is_no_placeholder() {
    let file = scratch("item");
    let cell = |text: &str| format!("<w:tc>{}</w:tc>", paragraph(text));
    let body = format!(
        "{}<w:tbl><w:tr>{}{}</w:tr></w:tbl>{}{}{}",
        paragraph("Invoice {{number}}"),
        cell("{{items.name}}"),
        cell("{{items.price}} {{currency}}"),
        paragraph("{{#notes}}"),
        paragraph("{{notes.text}} ({{currency}})"),
        paragraph("{{/notes}}"),
    );
    document(&file("in.docx"), &body, &[]);
    std::fs::write(
        file("items.csv"),
        "name,price\n{{number}},5\n{{ghost}},{{items.name}}\n",
    )
    .expect("write");
    std::fs::write(file("notes.csv"), "text\n{{currency}} {{#notes}}\n").expect("write");
    let args = [
        &file("in.docx"),
        &file("out.docx"),
        "--rows",
        "items",
        &file("items.csv"),
        "--rows",
        "notes",
        &file("notes.csv"),
        "number={{currency}}",
        "currency=EUR",
    ];
    let said = out("docxfill", &args);
    assert_eq!(
        said,
        "filled 9 placeholders; wrote rows and blocks 3 times for 3 items\n"
    );
    assert_eq!(
        out("docx2txt", &[&file("out.docx")]),
        "Invoice {{currency}}\n| {{number}} | 5 EUR |\n| {{ghost}} | {{items.name}} EUR |\n{{currency}} {{#notes}} (EUR)\n"
    );
    // A placeholder of a row without a value is still missed.
    let args = [
        &file("in.docx"),
        &file("out.docx"),
        "--rows",
        "items",
        &file("items.csv"),
        "--rows",
        "notes",
        &file("notes.csv"),
        "number=7",
    ];
    assert!(refused("docxfill", &args).contains("no value for currency;"));
}

#[test]
fn a_text_box_is_changed_with_the_run_it_stands_in() {
    let file = scratch("box");
    let body = "<w:p><w:r><w:t>Outer text</w:t><w:drawing><w:txbxContent><w:p><w:r><w:t>inner text</w:t></w:r></w:p></w:txbxContent></w:drawing></w:r></w:p>";
    document(&file("in.docx"), body, &[]);
    let args = [
        &file("in.docx"),
        &file("out.docx"),
        "--bold",
        "Outer",
        "--replace",
        "inner",
        "INNER",
    ];
    let said = out("docxedit", &args);
    assert!(
        said.starts_with("replaced 1,") && said.contains("formatted 1,"),
        "{said}"
    );
    let new = part(&file("out.docx"), "word/document.xml");
    assert!(
        new.contains("<w:r><w:rPr><w:b/></w:rPr><w:t xml:space=\"preserve\">Outer</w:t></w:r>"),
        "{new}"
    );
    assert!(new.contains(">INNER text</w:t>"), "{new}");
    // As tracked changes too, each with its own.
    let args = [
        &file("in.docx"),
        &file("out.docx"),
        "--track",
        "--replace",
        "Outer",
        "Outside",
        "--replace",
        "inner",
        "INNER",
    ];
    out("docxedit", &args);
    let new = part(&file("out.docx"), "word/document.xml");
    for text in [
        "<w:delText xml:space=\"preserve\">Outer<",
        ">Outside<",
        ">INNER<",
    ] {
        assert!(new.contains(text), "{text}: {new}");
    }
    let args = [&file("out.docx"), &file("back.docx"), "--reject-all"];
    out("docxedit", &args);
    let list = out("docxedit", &["--list", &file("back.docx")]);
    assert_eq!(list, "1\tOuter text\n2\tinner text\n");
}

#[test]
fn a_paragraph_without_content_takes_the_text_of_a_new_row() {
    let file = scratch("bare");
    let body = format!(
        "<w:p/>{}<w:tbl><w:tr><w:tc><w:p/></w:tc><w:tc>{}</w:tc></w:tr></w:tbl>",
        paragraph("first"),
        paragraph("b")
    );
    document(&file("in.docx"), &body, &[]);
    // It has no number of its own.
    assert_eq!(
        out("docxedit", &["--list", &file("in.docx")]),
        "1\tfirst\n2\tb\n"
    );
    let args = [&file("in.docx"), &file("out.docx"), "--add-row", "2", "x|y"];
    out("docxedit", &args);
    assert_eq!(
        out("docx2txt", &[&file("out.docx")]),
        "\nfirst\n|  | b |\n| x | y |\n"
    );
}

#[test]
fn tracked_ends_of_paragraphs_as_other_programs_write_them() {
    let file = scratch("ends");
    // White space before the properties, a mark with a closing tag, a
    // comment of the XML in a deletion, and a paragraph without content.
    let body = "<w:p>\n  <w:pPr><w:rPr><w:del w:id=\"1\" w:author=\"A\"></w:del></w:rPr></w:pPr><w:r><w:t>one</w:t></w:r></w:p>\
        <w:p><w:del w:id=\"2\" w:author=\"A\"><w:r><!-- old --><w:delText>, not</w:delText></w:r></w:del><w:r><w:t> two</w:t></w:r></w:p>\
        <w:p><w:pPr><w:rPr><w:del w:id=\"3\" w:author=\"A\"/></w:rPr></w:pPr><w:r><w:t>three</w:t></w:r></w:p><w:p/>\
        <w:p><w:r><w:t>four</w:t></w:r></w:p>";
    document(&file("in.docx"), body, &[]);
    let args = [&file("in.docx"), &file("out.docx"), "--accept-all"];
    assert_eq!(out("docxedit", &args), "accepted 3 tracked changes\n");
    assert_eq!(
        out("docx2txt", &[&file("out.docx")]),
        "one two\nthree\nfour\n"
    );
    let args = [&file("in.docx"), &file("out.docx"), "--reject-all"];
    out("docxedit", &args);
    assert_eq!(
        out("docx2txt", &[&file("out.docx")]),
        "one\n, not two\nthree\n\nfour\n"
    );
    let new = part(&file("out.docx"), "word/document.xml");
    assert!(
        new.contains("<!-- old -->") && !new.contains("w:del"),
        "{new}"
    );
}

#[test]
fn a_table_of_a_document_keeps_every_cell_or_is_refused() {
    let file = scratch("columns");
    let row = |n: usize| {
        let cells: Vec<String> = (1..=n).map(|c| format!("c{c}")).collect();
        format!("|{}|\n", cells.join("|"))
    };
    std::fs::write(file("wide.md"), format!("text\n\n{}", row(64))).expect("write");
    let said = refused("md2docx", &[&file("wide.md"), &file("out.docx")]);
    assert!(
        said.contains("the table of line 3: 64 columns, and a table has 63 at most"),
        "{said}"
    );
    std::fs::write(file("fits.md"), row(63)).expect("write");
    out("md2docx", &[&file("fits.md"), &file("out.docx")]);
    assert!(out("docx2txt", &[&file("out.docx")]).contains("| c62 | c63 |"));

    // An empty first cell is a cell.
    std::fs::write(file("empty.md"), "|Name|Amount|\n|-|-|\n||12|\n").expect("write");
    out("md2docx", &[&file("empty.md"), &file("out.docx")]);
    assert!(out("docx2txt", &[&file("out.docx")]).starts_with("| Name | Amount |\n|  | 12 |\n"));
}

#[test]
fn code_ends_at_a_fence_alone_on_its_line() {
    let file = scratch("fence");
    let text = "````\nfirst\n```example\nsecond\n```\nthird\n````\n\nafter *one_ two* it\n";
    std::fs::write(file("in.md"), text).expect("write");
    out("md2docx", &[&file("in.md"), &file("out.docx")]);
    assert_eq!(
        out("docx2txt", &[&file("out.docx")]),
        "first\n```example\nsecond\n```\nthird\nafter one_ two it\n"
    );
    let new = part(&file("out.docx"), "word/document.xml");
    assert_eq!(new.matches("w:val=\"Code\"").count(), 5, "{new}");

    let text = "# Code\n\n```\nfirst\n```example\nsecond\n```\n";
    std::fs::write(file("slide.md"), text).expect("write");
    out("md2pptx", &[&file("slide.md"), &file("out.pptx")]);
    let slide = part(&file("out.pptx"), "ppt/slides/slide1.xml");
    for line in ["first", "```example", "second"] {
        assert!(
            slide.contains(&format!("<a:t>{line}</a:t>")),
            "{line}: {slide}"
        );
    }
}

/// The number after `name="` … in the first tag of `xml` that begins with `tag`.
fn number(xml: &str, tag: &str, name: &str) -> usize {
    let from = xml.find(tag).unwrap_or_else(|| panic!("no {tag}"));
    let rest = &xml[from..];
    let at = rest.find(&format!("{name}=\"")).expect("attribute") + name.len() + 2;
    let digits: String = rest[at..]
        .chars()
        .take_while(char::is_ascii_digit)
        .collect();
    digits.parse().expect("number")
}

#[test]
fn a_table_of_a_slide_fits_or_is_refused() {
    let file = scratch("slide");
    let table = |rows: usize, columns: usize| {
        let cells: Vec<String> = (1..=columns).map(|c| format!("c{c}")).collect();
        format!("|{}|\n", cells.join("|")).repeat(rows)
    };
    let write = |text: String| {
        std::fs::write(file("in.md"), text).expect("write");
        run("md2pptx", &[&file("in.md"), &file("out.pptx")])
    };
    let said = |done: Output| String::from_utf8(done.stderr).expect("text");
    // The table's frame, from its top to its bottom, is on the slide.
    let bottom = || {
        let slide = part(&file("out.pptx"), "ppt/slides/slide1.xml");
        let frame = &slide[slide.find("<p:graphicFrame>").expect("table")..];
        assert_eq!(
            frame.matches("<a:tr ").count() * 370_840,
            number(frame, "<a:ext", "cy")
        );
        number(frame, "<a:off", "y") + number(frame, "<a:ext", "cy")
    };

    let done = write(format!("# T\n\n{}", table(14, 2)));
    assert_eq!(done.status.code(), Some(1));
    assert!(said(done).contains(
        "line 3: a table of 14 rows and 2 columns; a slide has room for 13 rows and 20 columns"
    ),);
    assert!(write(format!("# T\n\n{}", table(13, 20))).status.success());
    assert!(bottom() <= 6_858_000);
    let done = write(format!("# T\n\n{}", table(2, 21)));
    assert!(said(done).contains("a table of 2 rows and 21 columns"));

    // Under a text there is less room, of which the table takes what it
    // needs.
    assert!(
        write(format!("# T\n\nA line.\n\n{}", table(10, 2)))
            .status
            .success()
    );
    assert!(bottom() <= 6_858_000);
    let slide = part(&file("out.pptx"), "ppt/slides/slide1.xml");
    let text = &slide[slide.find("name=\"Content\"").expect("text")..];
    let frame = &slide[slide.find("<p:graphicFrame>").expect("table")..];
    assert!(
        number(text, "<a:off", "y") + number(text, "<a:ext", "cy") <= number(frame, "<a:off", "y")
    );
    let done = write(format!("# T\n\nA line.\n\n{}", table(11, 2)));
    assert!(said(done).contains("a slide has room for 10 rows under its text"));
}
