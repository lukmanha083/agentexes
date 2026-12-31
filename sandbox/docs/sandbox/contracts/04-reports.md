# Contract 04: reports in Word and PowerPoint, with pictures, charts and tables

Status: written on 20 December 2026. Steps R1, R2 and R4 to R7 are built and were opened in Word and PowerPoint for the web the same day (specification §5.21, §5.22); R3 is built the same day and waits for its check in Word; R8 and R9 are not. What only Office on a computer shows is in `office-check/desktop/`, which the user checks there.

## 1. Purpose

`md2docx` writes a Word document from Markdown: headings, lists, plain tables, bold and italic, in one plain look (specification §5.21). A report needs more: a picture, a chart of its figures, a table that looks like one, captions, a table of contents, a header and a footer. `md2pptx` (§5.22) lacks the same for slides.

This contract adds those to the two programs. It adds no new program and no new dependency. The charts are those `csv2xlsx` writes (`chart.rs`, specification §5.17): the same seven kinds, the same words.

## 2. What is written in the Markdown

1. **A picture** is a paragraph of its own: `![Units by region](units.png)`. The text in brackets is its caption and its description for a reader who cannot see it; the path is seen from the Markdown file's folder. `![…](units.png){width=12cm}` sets the width; the height follows from the picture's own proportions. Without a width the picture has its own size at 96 points an inch, and no more than the width of the text.
2. **A chart** is a fenced block whose first line names it, and whose content is its figures as CSV:

   ````
   ```chart column; x=A; y=B,C; title=Units and revenue; labels
   Region,Units,Revenue
   North,120,2400
   South,300,6100
   ```
   ````

   The words after `chart` are those of `--chart` (specification §5.17), without `at=` and `rows=`, with `size=` in centimetres (`size=14x8`) and `caption=`. The first line of the CSV names the series; `noheader` says that it holds values. A column of `x=` or `y=` that the CSV has not is refused.
3. **A table** is as before. A line `{table: style=grid; header; widths=4,2,2; align=l,r,r}` directly before it sets its look: `style=grid` (lines), `plain`, or `bands` (every second row shaded); `header` (the first row bold, shaded, and repeated on each page); the widths of its columns as parts of the whole; the alignment of each. Without the line a table is as it is written now. A cell that is a number is aligned to the right unless `align=` says otherwise.
4. **A caption** is numbered by the program: "Figure 1: Units by region" under a picture or a chart, "Table 1: …" over a table that is given one by `caption=` in its line. `--no-caption-numbers` leaves the numbers out.
5. **A table of contents** stands where a line `[[toc]]` is: the headings to the third level with their pages. The pages are not known to the program (§4): the list is a field Word fills when the document is opened or the field is updated, and it holds the headings without pages until then.
6. **A header and a footer**: `--header TEXT` and `--footer TEXT` on the command line; `{page}` and `{pages}` in either are the page's number and the number of pages. `--page-numbers` stays, and is `--footer '{page}'` in the middle.
7. **The page**: `--landscape`, `--paper a4` or `letter` (A4 without it), `--margins 2.5cm`.
8. In `md2pptx` a picture and a chart are written the same way and take the body of their slide, beside or under its text; `size=` is not said there. A slide **may** hold up to four pictures and charts, and still one table.

## 3. What is in the file

1. A picture is a part `word/media/imageN.png` or `.jpg` (`ppt/media/` in a presentation), copied as it is, stored without compression, with a relationship from the document and `Default` content types for the two extensions. The program reads only its size: of a PNG from `IHDR`, of a JPEG from its `SOF` marker. A file that is neither, or whose size cannot be read, is refused by name. No other format: a GIF, an SVG or a WebP is refused with the word that the Container converts it.
2. A chart is a part `word/charts/chartN.xml` in the format of an Excel chart, written by `chart.rs`, with two differences: it has no sheet to read, so it **must** hold its values (`numCache`, `strCache`) beside each reference; and it leads to a workbook of those values inside the document (`word/embeddings/Microsoft_Excel_WorksheetN.xlsx`, written by the code of `csv2xlsx`), so that "Edit data" in Word works. The references name the sheet of that workbook.
3. A caption is a paragraph of the style `Caption` with a field `SEQ Figure` or `SEQ Table`, with the number the program counted as the field's result, so that a program that does not compute fields shows it too.
4. A header and a footer are parts `word/header1.xml` and `word/footer1.xml`, named in the section's properties; `{page}` and `{pages}` are the fields `PAGE` and `NUMPAGES`.
5. A document written before this contract from the same Markdown and options **must** be byte for byte what it was, so that nothing changes for a caller who uses none of this.

## 4. What it is not

- The program lays nothing out: it does not know where a page ends. A table of contents has no page numbers until Word updated its field; "keep with next" is said for a caption and its picture, and no more.
- No picture is drawn, scaled, cut or converted, and no chart is made into a picture. A chart as a picture, and a PDF of the report, are a Container's work.
- No fonts and colours of one's choice, no footnotes, no columns, no text beside a picture (a picture stands in the line), no cover page. A firm's own look is a template filled with `docxfill`; pictures and charts as values in a template are **Open** (step R9).
- `docxedit` does not add any of this to a document that exists.

## 5. Limits

| Limit | Value | Reason |
|---|---|---|
| A picture | 4 MiB | A sandbox holds 14 MiB of its own files (specification §5.9), and the document holds the picture a second time |
| Pictures in a document | 64, and 10 MiB together | The same |
| Charts in a document | 32, of 50 series and 2,000 rows each | A chart's values are written three times: cache, workbook, and the Markdown |
| A command | 2,000 million instructions, 48 MiB | The sandbox's (specification §4); **Verify** in R8 with the largest document these limits allow |

What is over a limit is refused with the limit in the message, and nothing is written.

## 6. Tests

Every step has a test in `crates/guest-office/tests/` that reads the result back: every part parses as XML, every relationship leads to a part, every part has a content type, and `docx2txt` or `pptx2txt` prints the text with the captions. A damaged picture and a damaged chart block give an error, not a crash: a run of changed inputs as for the Excel programs. `worker/smoke/docx.mjs` gets a check for each program.

LibreOffice is not Word (CLAUDE.md, "Things that have gone wrong"). A step that changes what is written is done only when its file was opened in Word for the web, or PowerPoint for the web, without a message about repair, and looked as meant; the files go to `office-check/` as `12a` and on, and into its checklist.

## 7. Steps

Each step ends with `cargo fmt --all`, `cargo lint`, `cargo test --release`, `cargo wasm-check`, the guest programs built, the smoke test on local `workerd` and on Cloudflare, and `docs/sandbox/office-tools.md` and the specification brought in step. No step needs a deployment: the programs are not in the image.

| Step | Content | Done when |
|---|---|---|
| R1 | Pictures in `md2docx`: reading the size of a PNG and a JPEG (`picture.rs`), the media part, the relationship, the inline drawing, `{width=}`, the limits of §5 | Done on 20 December 2026: `tests/report.rs`; `office-check/12a-report-pictures-charts.docx` opened in Word for the web without a repair |
| R2 | Charts in `md2docx`: the fenced block, `chart.rs` taught to write its values beside each reference and to name another sheet, the chart part and its drawing, `size=` | Done the same day: the same test and file (columns with a line and a second axis, a pie, points with a curve and error bars); the Excel tests unchanged. The seven kinds are tested where they are written, in `chart.rs` |
| R3 | The workbook inside a chart, so that its data can be edited in Word | Built on 20 December 2026, in `md2docx` and `md2pptx` alike (`figure::workbook`; the chart's `externalData` leads to `embeddings/Microsoft_Excel_WorksheetN.xlsx`): the tests and the smoke test read every workbook back with `xlsx2csv`, on local `workerd` and on Cloudflare; LibreOffice draws the charts. **Verify**: `office-check/12a` and `12c` opened in Word and PowerPoint for the web without a repair, and "Edit Data" in Word on a computer (`office-check/desktop/`): the browser could not hand the files to the upload of Word for the web, so the user does both |
| R4 | Captions with numbers, and `--no-caption-numbers` | Done the same day for pictures and charts: the test; Word for the web shows the numbers as fields. "Table 1" comes with R5. **Verify**: "Update field" in Word on a computer, which Word for the web has not |
| R5 | The look of tables: the line before a table, `style=`, `header`, `widths=`, `align=`, a caption | Done on 20 December 2026: the test `tables_have_a_look_…` in `tests/report.rs`; the first row repeats on the next page of `office-check/12b-report-tables-contents-header-footer.docx` in Word for the web |
| R6 | `[[toc]]`, `--header`, `--footer`, `{page}`, `{pages}`, `--landscape`, `--paper`, `--margins` | Done the same day: the same test and file; header and footer show on every page in Word for the web, and the list shows its headings. **Verify**: that Word on a computer fills in the pages when it updates the fields, which Word for the web does not do |
| R7 | Pictures and charts in `md2pptx`: placed in the body of a slide, beside its text if it has text | Done on 20 December 2026: the test `a_presentation_has_its_pictures_and_charts_on_its_slides`; `office-check/12c-deck-pictures-charts.pptx` opened in PowerPoint for the web without a repair. Up to four a slide; the reading is shared with `md2docx` (`figure.rs`) |
| R8 | Measured in the sandbox: a report of 40 pages with 10 pictures and 10 charts, and the largest one the limits allow | The numbers in specification §5.21 and §5.22; the limits of §5 changed if they do not hold |
| R9 | **Open**, decided after R8: a picture or a chart as the value of a placeholder in `docxfill`, for a firm's template | — |

R1 and R2 are the report the user asked for; R3 to R6 make it a document one would send; R7 carries it to slides. R1, R2 and R5 do not depend on each other; R3 and R7 need R2; R4 needs R1 or R2.
