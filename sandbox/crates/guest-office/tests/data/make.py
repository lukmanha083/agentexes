# Writes the spreadsheets the tests read, with Python's standard library, and
# the CSV each must give. Run once, from the directory above this one
# (`tests`), which the paths below are seen from: python3 data/make.py
# The files are kept in the repository; this is how they were made.
import zipfile

NS = 'xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"'
HEAD = '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>\n'
TYPES = HEAD + '<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/></Types>'
RELS = HEAD + '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="xl/workbook.xml"/></Relationships>'

def book(path, sheets, strings=None, styles=None, pr="", how=zipfile.ZIP_DEFLATED, prefix=""):
    """sheets: [(name, target, xml of sheetData)]"""
    z = zipfile.ZipFile(path, "w", how)
    z.writestr("[Content_Types].xml", TYPES)
    z.writestr("_rels/.rels", RELS)
    z.writestr("xl/workbook.xml", HEAD + '<workbook %s xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">%s<sheets>%s</sheets></workbook>'
               % (NS, pr, "".join('<sheet name="%s" sheetId="%d" r:id="rId%d"/>' % (n, i + 1, i + 5) for i, (n, _, _) in enumerate(sheets))))
    z.writestr("xl/_rels/workbook.xml.rels", HEAD + '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">%s</Relationships>'
               % "".join('<Relationship Id="rId%d" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="%s"/>' % (i + 5, t) for i, (_, t, _) in enumerate(sheets)))
    if strings is not None:
        z.writestr("xl/sharedStrings.xml", HEAD + '<sst %s>%s</sst>' % (NS, strings))
    if styles is not None:
        z.writestr("xl/styles.xml", HEAD + '<styleSheet %s>%s</styleSheet>' % (NS, styles))
    for _, target, data in sheets:
        name = target.lstrip("/") if target.startswith("/") else "xl/" + target
        z.writestr(name, HEAD + '<%sworksheet %s><%ssheetData>%s</%ssheetData></%sworksheet>' % (prefix, NS.replace("xmlns", "xmlns:x") if prefix else NS, prefix, data, prefix, prefix))
    z.close()

# 1. Every kind of cell.
strings = ('<si><t>name</t></si><si><t>R&amp;D, "quoted"</t></si><si><r><t>rich </t></r><r><rPr><b/></rPr><t>text</t></r><rPh><t>spoken</t></rPh></si>'
           '<si><t xml:space="preserve"> padded </t></si><si><t>two\nlines</t></si><si><t>café &#x1F600; &#65;</t></si><si><t/></si>')
styles = ('<numFmts count="2"><numFmt numFmtId="164" formatCode="yyyy\\-mm\\-dd\\ hh:mm"/><numFmt numFmtId="165" formatCode="#,##0.00\\ &quot;days&quot;;[Red]\\-#,##0.00"/></numFmts>'
          '<cellStyleXfs count="1"><xf numFmtId="14"/></cellStyleXfs>'
          '<cellXfs count="5"><xf numFmtId="0"/><xf numFmtId="14"/><xf numFmtId="164"/><xf numFmtId="165"/><xf numFmtId="20"/></cellXfs>')
cells = ('<row r="1"><c r="A1" t="s"><v>0</v></c><c r="B1" t="s"><v>1</v></c><c r="C1" t="s"><v>2</v></c><c r="D1" t="s"><v>3</v></c><c r="E1" t="s"><v>4</v></c><c r="F1" t="s"><v>5</v></c><c r="G1" t="s"><v>6</v></c></row>'
         '<row r="2"><c r="A2"><v>42</v></c><c r="B2"><v>-0.125</v></c><c r="C2"><v>1.5E-3</v></c><c r="D2" t="b"><v>1</v></c><c r="E2" t="b"><v>0</v></c><c r="F2" t="e"><v>#DIV/0!</v></c></row>'
         '<row r="3"><c r="A3" s="1"><v>46373</v></c><c r="B3" s="2"><v>46373.354166666664</v></c><c r="C3" s="4"><v>0.75</v></c><c r="D3" s="3"><v>46373</v></c><c r="E3" s="1"><v>1</v></c><c r="F3" s="1"><v>59</v></c><c r="G3" s="1"><v>61</v></c></row>'
         '<row r="4"><c r="B4" t="inlineStr"><is><t>in &lt;line&gt;</t></is></c><c r="E4" t="str"><f>A2&amp;"x"</f><v>42x</v></c><c r="F4"><f>A2*2</f><v>84</v></c></row>'
         '<row r="6"><c r="A6" s="1"/><c r="C6" s="2"><v>46373.999999999</v></c><c r="AB6"><v>7</v></c></row>'
         '<row r="7"/>')
book("data/kinds.xlsx", [("first", "worksheets/sheet1.xml", cells), ("Second sheet", "/xl/worksheets/other.xml", '<row r="1"><c r="A1"><v>2</v></c></row>')], strings, styles)
open("data/kinds.csv", "w", newline="").write(
    'name,"R&D, ""quoted""",rich text," padded ","two\nlines",café \U0001F600 A,\n'
    '42,-0.125,1.5E-3,TRUE,FALSE,#DIV/0!\n'
    '2026-12-17,2026-12-17 08:30:00,18:00:00,46373,1900-01-01,1900-02-28,1900-03-01\n'
    ',in <line>,,,42x,84\n'
    ',,2026-12-18' + ',' * 24 + ',7\n'
    '\n')
open("data/kinds.second.csv", "w").write("2\n")

# 2. Stored without compression, tags with a prefix, dates from 1904, no shared strings.
book("data/stored.xlsx", [("only", "worksheets/sheet1.xml", '<x:row r="1"><x:c r="A1" s="1"><x:v>1</x:v></x:c><x:c t="inlineStr"><x:is><x:t>next</x:t></x:is></x:c><x:c><x:v>3</x:v></x:c></x:row>')],
     styles='<cellXfs><xf numFmtId="0"/><xf numFmtId="15"/></cellXfs>', pr='<workbookPr date1904="1"/>', how=zipfile.ZIP_STORED, prefix="x:")
open("data/stored.csv", "w").write("1904-01-02,next,3\n")

# 3. Enough rows that the compressed data has several blocks and the output
# is handed on in pieces: text that repeats little, so that the codes are long.
import hashlib
rows, lines, shared, index = [], [], [], {}
for i in range(1, 6001):
    word = hashlib.sha256(str(i).encode()).hexdigest()[: 8 + i % 40]
    if i % 3 == 0:
        index.setdefault(word, len(shared)); shared.append(word) if len(shared) == index[word] else None
        cell = '<c r="B%d" t="s"><v>%d</v></c>' % (i, index[word])
    else:
        cell = '<c r="B%d" t="inlineStr"><is><t>%s</t></is></c>' % (i, word)
    rows.append('<row r="%d"><c r="A%d"><v>%d</v></c>%s<c r="C%d"><v>%s</v></c></row>' % (i, i, i, cell, i, i / 7))
    lines.append("%d,%s,%s\n" % (i, word, i / 7))
book("data/many.xlsx", [("rows", "worksheets/sheet1.xml", "".join(rows))], "".join("<si><t>%s</t></si>" % w for w in shared))
open("data/many.csv", "w").write("".join(lines))

# ---- Word documents, for docx2txt and docxfill ----
W = 'xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006" xmlns:wps="http://schemas.microsoft.com/office/word/2010/wordprocessingShape"'

def docx(path, body, parts=None, main="word/document.xml"):
    z = zipfile.ZipFile(path, "w", zipfile.ZIP_DEFLATED)
    z.writestr("[Content_Types].xml", TYPES)
    z.writestr("_rels/.rels", RELS.replace("xl/workbook.xml", main))
    z.writestr(main, HEAD + '<w:document %s><w:body>%s<w:sectPr><w:pgSz w:w="11906" w:h="16838"/></w:sectPr></w:body></w:document>' % (W, body))
    for name, (root, content) in (parts or {}).items():
        z.writestr(main.rsplit("/", 1)[0] + "/" + name, HEAD + '<w:%s %s>%s</w:%s>' % (root, W, content, root))
    z.close()

def p(text, style=None, num=None, pr=""):
    ppr = ('<w:pStyle w:val="%s"/>' % style if style else "") + ('<w:numPr><w:ilvl w:val="%d"/><w:numId w:val="%d"/></w:numPr>' % (num[1], num[0]) if num else "") + pr
    runs = text if text.startswith("<") else '<w:r><w:t xml:space="preserve">%s</w:t></w:r>' % text
    return '<w:p>%s%s</w:p>' % ('<w:pPr>%s</w:pPr>' % ppr if ppr else "", runs)

def r(text, pr=""):
    return '<w:r>%s<w:t xml:space="preserve">%s</w:t></w:r>' % ('<w:rPr>%s</w:rPr>' % pr if pr else "", text)

styles = ('<w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style>'
          '<w:style w:type="paragraph" w:styleId="Titel"><w:name w:val="Title"/></w:style>'
          # A heading by its name, with an id in another language, numbered by its style.
          '<w:style w:type="paragraph" w:styleId="berschrift1"><w:name w:val="heading 1"/><w:basedOn w:val="Normal"/><w:pPr><w:numPr><w:numId w:val="1"/></w:numPr><w:outlineLvl w:val="0"/></w:pPr></w:style>'
          '<w:style w:type="paragraph" w:styleId="berschrift2"><w:name w:val="heading 2"/><w:pPr><w:numPr><w:ilvl w:val="1"/><w:numId w:val="1"/></w:numPr></w:pPr></w:style>'
          # A style of a firm, based on a heading; and one that a list gives its level.
          '<w:style w:type="paragraph" w:styleId="Clause"><w:name w:val="Clause"/><w:basedOn w:val="berschrift2"/></w:style>'
          '<w:style w:type="paragraph" w:styleId="Sub"><w:name w:val="Sub clause"/><w:pPr><w:numPr><w:numId w:val="1"/></w:numPr></w:pPr></w:style>')
def lvl(i, fmt, text, start=1, extra=""):
    return '<w:lvl w:ilvl="%d"><w:start w:val="%d"/><w:numFmt w:val="%s"/>%s<w:lvlText w:val="%s"/><w:pPr><w:ind w:left="720"/></w:pPr></w:lvl>' % (i, start, fmt, extra, text)
numbering = ('<w:abstractNum w:abstractNumId="0">' + lvl(0, "decimal", "%1.") + lvl(1, "decimal", "%1.%2") + lvl(2, "lowerLetter", "(%3)", extra='<w:pStyle w:val="Sub"/>') + lvl(3, "lowerRoman", "(%4)") + '</w:abstractNum>'
             '<w:abstractNum w:abstractNumId="1">' + lvl(0, "bullet", "") + '</w:abstractNum>'
             '<w:abstractNum w:abstractNumId="2">' + lvl(0, "upperRoman", "Article %1", start=4) + lvl(1, "decimal", "%1.%2", extra="<w:isLgl/>") + lvl(2, "upperLetter", "%3)") + '</w:abstractNum>'
             '<w:num w:numId="1"><w:abstractNumId w:val="0"/></w:num><w:num w:numId="2"><w:abstractNumId w:val="1"/></w:num><w:num w:numId="3"><w:abstractNumId w:val="2"/></w:num>'
             # The same definition again, counted on; and once more, begun anew.
             '<w:num w:numId="4"><w:abstractNumId w:val="2"/></w:num>'
             '<w:num w:numId="5"><w:abstractNumId w:val="2"/><w:lvlOverride w:ilvl="0"><w:startOverride w:val="1"/></w:lvlOverride></w:num>')
table = ('<w:tbl><w:tblPr><w:tblStyle w:val="TableGrid"/></w:tblPr><w:tblGrid><w:gridCol w:w="100"/></w:tblGrid>'
         '<w:tr><w:trPr><w:tblHeader/></w:trPr><w:tc><w:tcPr><w:tcW w:w="100"/></w:tcPr>' + p("Party") + '</w:tc><w:tc>' + p("Role") + '</w:tc></w:tr>'
         '<w:tr><w:tc>' + p("Acme &amp; Sons Ltd") + p("London") + '</w:tc><w:tc>' + p("Seller")
         + '<w:tbl><w:tr><w:tc>' + p("in") + '</w:tc><w:tc>' + p("ner") + '</w:tc></w:tr></w:tbl>' + p("") + '</w:tc></w:tr></w:tbl>')
textbox = ('<w:r><mc:AlternateContent><mc:Choice Requires="wps"><w:drawing><wps:txbx><w:txbxContent>' + p("In a box") + '</w:txbxContent></wps:txbx></w:drawing></mc:Choice>'
           '<mc:Fallback><w:pict><w:txbxContent>' + p("In a box") + '</w:txbxContent></w:pict></mc:Fallback></mc:AlternateContent></w:r>')
body = "".join([
    p("Supply Agreement", "Titel"),
    p("Definitions", "berschrift1"),
    p("In this Agreement:", "Clause"),
    p("&#8220;Goods&#8221; means the goods;", "Sub"),
    p("&#8220;Price&#8221; means:", "Sub"),
    p("the list price; and", num=(1, 3)),
    p("any tax.", num=(1, 3)),
    p("A paragraph without a number, with a tab<w:r><w:tab/><w:t>and</w:t><w:br/><w:t>a line break, a hyphen</w:t><w:noBreakHyphen/><w:t>ated word.</w:t></w:r>".replace("A paragraph without a number, with a tab<w:r>", "<w:r><w:t>A paragraph without a number, with a tab</w:t>"),
      pr='<w:tabs><w:tab w:val="left" w:pos="720"/></w:tabs><w:rPr><w:b/></w:rPr>'),
    p("Term", "berschrift1"),
    p("This Agreement runs for five years.", "Clause"),
    # Changes: an insertion, a deletion, a move, an old numbering, an inserted paragraph mark.
    p(r("The Buyer shall pay within ") + '<w:del w:id="1" w:author="A" w:date="2026-01-01T00:00:00Z"><w:r><w:delText>30</w:delText></w:r></w:del>'
      '<w:ins w:id="2" w:author="B"><w:r><w:t>45</w:t></w:r></w:ins>' + r(" days")
      + '<w:moveFrom w:id="3" w:author="B"><w:r><w:t> of invoice</w:t></w:r></w:moveFrom>' + r(".") + '<w:moveTo w:id="4" w:author="B"><w:r><w:t> Moved here.</w:t></w:r></w:moveTo>',
      "Clause", pr='<w:rPr><w:ins w:id="5" w:author="B"/></w:rPr><w:pPrChange w:id="6" w:author="B"><w:pPr><w:pStyle w:val="Normal"/><w:numPr><w:ilvl w:val="0"/><w:numId w:val="2"/></w:numPr></w:pPr></w:pPrChange>'),
    p("a bullet", num=(2, 0)), p("another", num=(2, 0)),
    p("not in the list after all", "Clause", num=(0, 0)),
    p(r("A note") + '<w:r><w:footnoteReference w:id="2"/></w:r>' + r(" and another") + '<w:r><w:endnoteReference w:id="1"/></w:r>' + r(", the first again")
      + '<w:r><w:footnoteReference w:id="2"/></w:r>' + '<w:commentRangeStart w:id="0"/>' + r(" and a remark") + '<w:commentRangeEnd w:id="0"/><w:r><w:commentReference w:id="0"/></w:r>' + r(".")),
    table,
    p(r("Before the box. ") + textbox + r("After it.")),
    p("Sale", num=(3, 0)), p("Delivery", num=(3, 1)), p("by sea", num=(3, 2)), p("Payment", num=(4, 0)), p("Annex", num=(5, 0)), p("Annex item", num=(5, 1)),
    p('<w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText> PAGE </w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r><w:r><w:t>7</w:t></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r>'
      '<w:hyperlink w:anchor="x"><w:r><w:t xml:space="preserve"> link</w:t></w:r></w:hyperlink><w:sdt><w:sdtPr><w:alias w:val="Name"/><w:text/></w:sdtPr><w:sdtContent><w:r><w:t xml:space="preserve"> control</w:t></w:r></w:sdtContent></w:sdt>'),
])
notes = lambda kind, items: "".join('<w:%s w:id="%d"%s>%s</w:%s>' % (kind, i, t, c, kind) for i, t, c in items)
parts = {
    "styles.xml": ("styles", styles), "numbering.xml": ("numbering", numbering),
    "footnotes.xml": ("footnotes", notes("footnote", [(0, ' w:type="separator"', p("<w:r><w:separator/></w:r>")), (2, "", p('<w:r><w:footnoteRef/></w:r><w:r><w:t xml:space="preserve"> See clause 1.2.</w:t></w:r>') + p("Second paragraph."))])),
    "endnotes.xml": ("endnotes", notes("endnote", [(1, "", p("An endnote."))])),
    "comments.xml": ("comments", '<w:comment w:id="0" w:author="Jane Doe" w:date="2026-01-01T00:00:00Z" w:initials="JD">' + p("Is this &lt;right&gt;?") + '</w:comment>'),
}
docx("data/contract.docx", body, parts)
common = '''# Supply Agreement
# 1. Definitions
## 1.1 In this Agreement:
(a) “Goods” means the goods;
(b) “Price” means:
(i) the list price; and
(ii) any tax.
A paragraph without a number, with a tab\tand
a line break, a hyphen-ated word.
# 2. Term
## 2.1 This Agreement runs for five years.
%s
- a bullet
- another
## not in the list after all
A note[^1] and another[^2], the first again[^1] and a remark%s.
| Party | Role |
| Acme & Sons Ltd / London | Seller / | in | ner | /  |
Before the box. After it.
In a box
Article IV Sale
4.1 Delivery
A) by sea
Article V Payment
Article I Annex
1.1 Annex item
7 link control

[^1]:  See clause 1.2.
Second paragraph.
[^2]: An endnote.
'''
open("data/contract.txt", "w").write(common % ("## 2.2 The Buyer shall pay within 45 days. Moved here.", ""))
open("data/contract.changes.txt", "w").write(common % ("## 2.2 The Buyer shall pay within [-30-]{+45+} days[- of invoice-].{+ Moved here.+}", "[c0]") + "\n[c0] Jane Doe: Is this <right>?\n")

# A document in another place of the archive, with nothing beside it.
docx("data/bare.docx", p("Only this."), main="doc/main.xml")
open("data/bare.txt", "w").write("Only this.\n")

# A template: placeholders whole, in pieces as Word leaves them, twice in a
# paragraph, in a table, a header, a footnote and a text box; and what is none.
split = (r("Between ") + r("{{", "<w:b/>") + '<w:proofErr w:type="spellStart"/>' + r("party", "<w:b/><w:i/>") + '<w:proofErr w:type="spellEnd"/><w:bookmarkStart w:id="0" w:name="b"/>' + r("}}", "<w:b/>") + r(" and {{ other.party }}{{role-2}}, dated {") + r("{date}} {{da") + r("te}}."))
tbody = "".join([
    p("{{title}}", "Titel"),
    p(split),
    p("Address: {{address}}"),
    '<w:tbl><w:tr><w:tc>' + p("Fee") + '</w:tc><w:tc>' + p("{{fee}} per {{unit}}") + '</w:tc></w:tr></w:tbl>',
    p(r("Box: ") + textbox.replace("In a box", "{{party}} in a box")),
    p("Not placeholders: {{ }} {single} {{two words}} {{open and }}closed{{. Kept: {{unknown}}."),
    p(r("Note") + '<w:r><w:footnoteReference w:id="2"/></w:r>' + '<w:del w:id="9" w:author="A"><w:r><w:delText>{{party}}</w:delText></w:r></w:del>'),
])
tparts = {
    "styles.xml": ("styles", styles),
    "header1.xml": ("hdr", p("{{title}} - draft of {{date}}")),
    "footnotes.xml": ("footnotes", notes("footnote", [(2, "", p("Signed by {{party}}."))])),
}
docx("data/template.docx", tbody, tparts)
open("data/template.values", "w").write("party=Acme & Sons <Ltd>\nother.party=Béta GmbH\nrole-2= (the “Buyer”)\naddress=1 High Street\\nLondon\\\\EC1\ndate=17 December 2026\n\nfee=1,000\nunit=month\nunknown-key=x\n")
filled = '''# The "Deal"
Between Acme & Sons <Ltd> and Béta GmbH (the “Buyer”), dated 17 December 2026 17 December 2026.
Address: 1 High Street
London\\EC1
| Fee | 1,000 per month |
Box: 
Acme & Sons <Ltd> in a box
Not placeholders: {{ }} {single} {{two words}} {{open and }}closed{{. Kept: {{unknown}}.
Note[^1]

[^1]: Signed by Acme & Sons <Ltd>.
'''
open("data/template.filled.txt", "w").write(filled)

# ---- A workbook for xlsxedit: parts it must keep (a chart, a drawing), a
# calculation chain it must take out, rows and cells without references,
# a row without cells, and a formula other cells share.
z = zipfile.ZipFile("data/parts.xlsx", "w", zipfile.ZIP_DEFLATED)
z.writestr("[Content_Types].xml", TYPES.replace("</Types>", '<Override PartName="/xl/calcChain.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.calcChain+xml"/><Override PartName="/xl/charts/chart1.xml" ContentType="application/vnd.openxmlformats-officedocument.drawingml.chart+xml"/></Types>'))
z.writestr("_rels/.rels", RELS)
z.writestr("xl/workbook.xml", HEAD + '<workbook %s xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><sheets><sheet name="Data" sheetId="1" r:id="rId1"/></sheets><calcPr calcId="191029"/></workbook>' % NS)
z.writestr("xl/_rels/workbook.xml.rels", HEAD + '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/><Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/calcChain" Target="calcChain.xml"/></Relationships>')
z.writestr("xl/calcChain.xml", HEAD + '<calcChain %s><c r="C1" i="1"/><c r="C2" i="1"/></calcChain>' % NS)
z.writestr("xl/charts/chart1.xml", HEAD + '<c:chartSpace xmlns:c="http://schemas.openxmlformats.org/drawingml/2006/chart"><c:chart><c:f>Data!$A$1:$A$3</c:f></c:chart></c:chartSpace>')
z.writestr("xl/media/image1.png", bytes(range(256)) * 20, zipfile.ZIP_STORED)
z.writestr("xl/worksheets/sheet1.xml", HEAD + '<worksheet %s><dimension ref="A1:C3"/><sheetData>'
           '<row spans="1:3"><c><v>1</v></c><c><v>2</v></c><c r="C1"><f t="shared" ref="C1:C2" si="0">A1+B1</f><v>3</v></c></row>'
           '<row r="2"><c r="A2"><v>10</v></c><c r="B2"><v>20</v></c><c r="C2"><f t="shared" si="0"/><v>30</v></c></row>'
           '<row r="3"/><row r="5"><c r="B5" t="str"><f>"x"&amp;A1</f><v>x1</v></c></row>'
           '</sheetData><mergeCells count="1"><mergeCell ref="A7:B7"/></mergeCells></worksheet>' % NS)
z.close()

# ---- A presentation for pptx2txt: slides in another order than their
# files, a title, levels of a list, a table, what is on every slide, a
# text given twice for older readers, and notes.
P = 'xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006"'
REL = "http://schemas.openxmlformats.org/officeDocument/2006/relationships"
def rels(items):
    return HEAD + '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">%s</Relationships>' % "".join('<Relationship Id="%s" Type="%s/%s" Target="%s"/>' % (i, REL, t, target) for i, t, target in items)
def shape(role, paragraphs):
    ph = '<p:nvPr><p:ph type="%s"/></p:nvPr>' % role if role else '<p:nvPr/>'
    return '<p:sp><p:nvSpPr><p:cNvPr id="2" name="x"/><p:cNvSpPr/>%s</p:nvSpPr><p:spPr/><p:txBody><a:bodyPr/>%s</p:txBody></p:sp>' % (ph, "".join(paragraphs))
def ap(text, lvl=0):
    return '<a:p>%s%s</a:p>' % ('<a:pPr lvl="%d"/>' % lvl if lvl else "", text if text.startswith("<") else '<a:r><a:rPr lang="en-GB"/><a:t>%s</a:t></a:r>' % text)
def slide(root, shapes):
    return HEAD + '<p:%s %s><p:cSld><p:spTree>%s</p:spTree></p:cSld></p:%s>' % (root, P, "".join(shapes), root)
tbl = '<p:graphicFrame><p:nvGraphicFramePr><p:nvPr/></p:nvGraphicFramePr><a:graphic><a:graphicData><a:tbl><a:tr><a:tc><a:txBody>%s</a:txBody></a:tc><a:tc><a:txBody>%s%s</a:txBody></a:tc></a:tr></a:tbl></a:graphicData></a:graphic></p:graphicFrame>' % (ap("Region"), ap("EU"), ap("UK"))
z = zipfile.ZipFile("data/deck.pptx", "w", zipfile.ZIP_DEFLATED)
z.writestr("[Content_Types].xml", TYPES)
z.writestr("_rels/.rels", RELS.replace("xl/workbook.xml", "ppt/presentation.xml"))
z.writestr("ppt/presentation.xml", HEAD + '<p:presentation %s><p:sldMasterIdLst><p:sldMasterId id="2147483648" r:id="rId1"/></p:sldMasterIdLst><p:sldIdLst><p:sldId id="257" r:id="rId7"/><p:sldId id="256" r:id="rId3"/></p:sldIdLst></p:presentation>' % P)
z.writestr("ppt/_rels/presentation.xml.rels", rels([("rId1", "slideMaster", "slideMasters/slideMaster1.xml"), ("rId3", "slide", "slides/slide1.xml"), ("rId7", "slide", "/ppt/slides/slide2.xml")]))
z.writestr("ppt/slideMasters/slideMaster1.xml", slide("sldMaster", [shape("title", [ap("Click to edit the title")])]))
z.writestr("ppt/slides/slide2.xml", slide("sld", [
    shape("ctrTitle", [ap("Plan &amp; budget <2027>".replace("<", "&lt;").replace(">", "&gt;"))]),
    shape("subTitle", [ap('<a:r><a:t>Two </a:t></a:r><a:r><a:rPr b="1"/><a:t>runs</a:t></a:r><a:br/><a:r><a:t>and a break</a:t></a:r>'), ap("")]),
    shape("sldNum", [ap('<a:fld id="{1}" type="slidenum"><a:t>1</a:t></a:fld>')]), shape("ftr", [ap("Confidential")]), shape("dt", [ap("17/12/2026")])]))
z.writestr("ppt/slides/slide1.xml", slide("sld", [
    shape("title", [ap("Findings")]),
    shape("body", [ap("First"), ap("under it", 1), ap("deeper", 2), ap("Second")]),
    tbl,
    '<mc:AlternateContent><mc:Choice Requires="x">%s</mc:Choice><mc:Fallback>%s</mc:Fallback></mc:AlternateContent>' % (shape(None, [ap("Said once")]), shape(None, [ap("Said once")]))]))
z.writestr("ppt/slides/_rels/slide1.xml.rels", rels([("rId1", "slideLayout", "../slideLayouts/slideLayout1.xml"), ("rId2", "notesSlide", "../notesSlides/notesSlide1.xml")]))
z.writestr("ppt/notesSlides/notesSlide1.xml", slide("notes", [shape("sldImg", []), shape("body", [ap("Say why."), ap("Then pause.")]), shape("sldNum", [ap("2")])]))
z.close()
open("data/deck.txt", "w").write("# Slide 1\n## Plan & budget <2027>\nTwo runs and a break\n\n# Slide 2\n## Findings\nFirst\n  under it\n    deeper\nSecond\n| Region | EU / UK |\nSaid once\n")
open("data/deck.notes.txt", "w").write("# Slide 1\n## Plan & budget <2027>\nTwo runs and a break\n\n# Slide 2\n## Findings\nFirst\n  under it\n    deeper\nSecond\n| Region | EU / UK |\nSaid once\nNote: Say why.\nNote: Then pause.\n")

# 9. Formulas for xlsxcalc: shared ones, names, an array formula, a circle,
# what it does not compute, and where LibreOffice is not Excel. (formulas.xlsx
# is another matter: 281 formulas that LibreOffice 26 computed, from
# csv2xlsx --formulas and soffice --convert-to xlsx.)
def f(ref, formula, attrs="", value=""):
    return '<c r="%s"><f%s>%s</f>%s</c>' % (ref, attrs, formula.replace("&", "&amp;").replace("<", "&lt;").replace(">", "&gt;"), value)
def n(ref, value):
    return '<c r="%s"><v>%s</v></c>' % (ref, value)
calc = "".join('<row r="%d">%s</row>' % (i + 1, "".join(cells)) for i, cells in enumerate([
    [n("A1", 10), n("B1", 20), f("C1", "A1+B1", ' t="shared" ref="C1:C3" si="0"')],
    [n("A2", 1), n("B2", 2), '<c r="C2"><f t="shared" si="0"/><v>999</v></c>'],
    [n("A3", 5), n("B3", 7), '<c r="C3"><f t="shared" si="0"/></c>'],
    [f("A4", "SUM(C1:C3)"), f("B4", "Total*2"), f("C4", "Local+1")],
    [f("A5", "B5+1"), f("B5", "A5+1"), f("C5", "A5*2")],
    [f("A6", "XIRR(A1:A3,B1:B3)", value="<v>0.5</v>"), f("B6", "A6+1", value="<v>1.5</v>"), f("C6", "IF(TRUE,1,A6)")],
    [f("A7", "A1:B1*2", ' t="array" ref="A7:B7"', "<v>20</v>"), n("B7", 40), f("C7", "B7+1", value="<v>41</v>")],
    [f("A8", "TRUE>5"), f("B8", 'SUM(A1:A3,"5",TRUE)'), f("C8", "SQRT(-1)")],
    [f("A9", 'CONCATENATE("a",1,TRUE)'), f("B9", "COUNT(Nothing)"), f("C9", "VLOOKUP(1,A1:B3,9,FALSE)")],
    [f("A10", "VLOOKUP(6,A1:B3,2)"), f("B10", '"1/2/2026"+1'), f("C10", "A1:A3")],
    [f("A11", "Other!A1+Other!B1"), f("B11", "SUM(Other!A:A)"), f("C11", "'Other'!A1&\"%\"")],
    [f("A12", "SUM(A1:A3)", ' t="array" ref="A12"'), f("B12", "0.1+0.2=0.3"), f("C12", 'IF(A12>10,"",5)')],
    [f("A13", "SUMPRODUCT((A1:A3>1)*B1:B3)"), f("B13", "Missing!A1"), f("C13", "1+")],
]))
names = ('<definedNames><definedName name="Total">Calc!$A$4</definedName><definedName name="Local" localSheetId="0">Other!$A$1</definedName>'
         '<definedName name="_xlnm.Print_Area" localSheetId="0">Calc!$A$1:$C$13</definedName></definedNames>')
book("data/calc.xlsx", [("Calc", "worksheets/sheet1.xml", calc), ("Other", "worksheets/sheet2.xml", '<row r="1"><c r="A1"><v>100</v></c><c r="B1" t="s"><v>0</v></c></row>')],
     "<si><t>x</t></si>", pr=names)

# ---- A workbook for xlsxedit --insert-rows and --delete-rows: a formula
# cells share, one over several cells, references within the sheet and from
# another, to a row, a range and whole columns; merged cells, a rule for a
# look and two for what a cell may hold, a link, a filter and named ranges.
def c(ref, formula=None, value=None, attrs=""):
    f = "" if formula is None else formula if formula.startswith("<f") else "<f>%s</f>" % formula
    v = "" if value is None else "<v>%s</v>" % value
    return '<c r="%s"%s>%s%s</c>' % (ref, attrs, f, v)

rows = ['<row r="1"><c r="A1" t="inlineStr"><is><t>n</t></is></c><c r="B1" t="inlineStr"><is><t>v</t></is></c><c r="C1" t="inlineStr"><is><t>twice</t></is></c></row>']
for i in range(2, 10):
    shared = '<f t="shared" ref="C2:C9" si="0">B2*2</f>' if i == 2 else '<f t="shared" si="0"/>'
    rows.append('<row r="%d">%s%s%s</row>' % (i, c("A%d" % i, value=i - 1), c("B%d" % i, value=(i - 1) * 10), c("C%d" % i, shared, (i - 1) * 20)))
rows.append('<row r="10">' + c("B10", "SUM(B2:B9)", 360) + c("C10", "SUM(C$2:C9)", 720) + '</row>')
rows.append('<row r="11">' + c("B11", "B10-B2", 350) + c("C11", '<f t="array" ref="C11">SUM(B2:B9*2)</f>', 720) + '</row>')
rows.append('<row r="12">' + c("B12", "'Sum up'!A9+Data!B5", 80) + c("C12", 'IF(B5&gt;B6,"B5",B6-B5)', 10) + c("D12", "SUM(top)+SUM(5:5)", 184) + '</row>')
data = ('<sheetViews><sheetView workbookViewId="0"><pane ySplit="1" topLeftCell="A8" activePane="bottomLeft" state="frozen"/><selection pane="bottomLeft" activeCell="B6" sqref="B6:C7"/></sheetView></sheetViews>'
        '<sheetData>' + "".join(rows) + '</sheetData>'
        '<autoFilter ref="A1:C9"/>'
        '<mergeCells count="3"><mergeCell ref="A14:C15"/><mergeCell ref="E5:F6"/><mergeCell ref="E2:E8"/></mergeCells>'
        '<conditionalFormatting sqref="B2:B9"><cfRule type="expression" priority="1"><formula>B2&gt;$B$10/8</formula></cfRule></conditionalFormatting>'
        '<dataValidations count="2"><dataValidation type="whole" sqref="A2:A9"><formula1>1</formula1><formula2>$B$10</formula2></dataValidation>'
        '<dataValidation type="list" sqref="A5 A6"><formula1>$A$2:$A$4</formula1></dataValidation></dataValidations>'
        '<hyperlinks><hyperlink ref="A6" location="\'Sum up\'!A1"/><hyperlink ref="A12" location="Data!B5"/></hyperlinks>')
up = ('<sheetData><row r="1">' + c("A1", "Data!B10", 360) + c("B1", '<f t="shared" ref="B1:B3" si="0">A1*2</f>', 720) + '</row>'
      '<row r="2">' + c("A2", '<f t="shared" ref="A2:A4" si="1">Data!B2+1</f>', 11) + c("B2", '<f t="shared" si="0"/>', 22) + '</row>'
      '<row r="3">' + c("A3", '<f t="shared" si="1"/>', 21) + c("B3", '<f t="shared" si="0"/>', 42) + '</row>'
      '<row r="4">' + c("A4", '<f t="shared" si="1"/>', 31) + '</row>'
      '<row r="6">' + c("A6", "SUM(Data!B2:B9)", 360) + '</row>'
      '<row r="7">' + c("A7", "SUM(Data!B:B)+SUM(top)", 1210) + '</row>'
      '<row r="9">' + c("A9", "Data!B5", 40) + c("B9", "A9+B5", 40) + '</row></sheetData>'
      '<hyperlinks><hyperlink ref="B6" location="Data!A9"/></hyperlinks>')
z = zipfile.ZipFile("data/rows.xlsx", "w", zipfile.ZIP_DEFLATED)
z.writestr("[Content_Types].xml", TYPES.replace("</Types>", '<Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/><Override PartName="/xl/worksheets/sheet1.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/><Override PartName="/xl/worksheets/sheet2.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/></Types>'))
z.writestr("_rels/.rels", RELS)
z.writestr("xl/workbook.xml", HEAD + '<workbook %s xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><sheets><sheet name="Data" sheetId="1" r:id="rId1"/><sheet name="Sum up" sheetId="2" r:id="rId2"/></sheets>'
           '<definedNames><definedName name="_xlnm._FilterDatabase" localSheetId="0" hidden="1">Data!$A$1:$C$9</definedName><definedName name="top">Data!$B$2:$B$4</definedName></definedNames></workbook>' % NS)
z.writestr("xl/_rels/workbook.xml.rels", HEAD + '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/><Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet2.xml"/></Relationships>')
z.writestr("xl/worksheets/sheet1.xml", HEAD + '<worksheet %s><dimension ref="A1:D12"/>%s</worksheet>' % (NS, data))
z.writestr("xl/worksheets/sheet2.xml", HEAD + '<worksheet %s>%s</worksheet>' % (NS, up))
z.close()
