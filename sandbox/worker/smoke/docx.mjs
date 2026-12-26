// Smoke test of the guest programs `docx2txt` and `docxfill` (specification
// §5.16), `docxedit` (§5.19), `pptx2txt` (§5.20), `md2docx` (§5.21) and `md2pptx` (§5.22): the programs are written into a new sandbox as files; a contract
// is read as text, a template is filled, and the result is read back.
// Build them first: scripts/build-guest.sh
// Run: cd worker && wrangler dev --local --port 8799
//      node worker/smoke/docx.mjs http://localhost:8799
// The Worker's token is read from worker/.dev.vars. The documents are those
// of the programs' own tests (crates/guest-office/tests/data).

import assert from "node:assert/strict";
import { readFileSync } from "node:fs";

const base = process.argv[2];
if (!base) {
  console.error("usage: node worker/smoke/docx.mjs <URL of the Worker>");
  process.exit(2);
}
const secret = readFileSync(new URL("../.dev.vars", import.meta.url), "utf8")
  .match(/^SANDBOX_TOKEN=(.*)$/m)[1]
  .trim();
const program = (name) => readFileSync(new URL(`../guest/${name}`, import.meta.url));
const data = (name) => readFileSync(new URL(`../../crates/guest-office/tests/data/${name}`, import.meta.url));
const box = `docx-${Date.now()}`;
console.log(`sandbox ${box} at ${base}`);

const headers = { authorization: `Bearer ${secret}` };
async function put(path, bytes, mode) {
  const url = `${base}/${box}/file?path=${encodeURIComponent(path)}${mode ? `&mode=${mode}` : ""}`;
  const response = await fetch(url, { method: "PUT", headers, body: bytes });
  assert.equal(response.status, 200, await response.text());
}
async function exec(cmd) {
  const response = await fetch(`${base}/${box}/exec`, {
    method: "POST",
    headers: { ...headers, "content-type": "application/json" },
    body: JSON.stringify({ cmd }),
  });
  const r = { ...(await response.json()), http: response.status };
  assert.deepEqual([r.http, r.status], [200, "exited"], `${cmd}: ${JSON.stringify(r)}`);
  return r;
}
const millions = (r) => `${(r.instructions / 1e6).toFixed(1)} million instructions`;
let passed = 0;
async function check(name, work) {
  try {
    await work();
  } catch (error) {
    // What this test made is deleted also when it fails.
    await fetch(`${base}/${box}`, { method: "DELETE", headers });
    throw error;
  }
  passed += 1;
  console.log(`ok   ${name}`);
}

await check("the programs are written into the sandbox and run", async () => {
  await put("/usr/local/bin/docx2txt", program("docx2txt"), "755");
  await put("/usr/local/bin/docxfill", program("docxfill"), "755");
  // To read back the workbook inside a chart (contract 04, step R3).
  await put("/usr/local/bin/xlsx2csv", program("xlsx2csv"), "755");
  const r = await exec("docx2txt; echo $?; docxfill; echo $?; docx2txt /etc/passwd; echo $?");
  assert.equal(r.stdout, "2\n2\n1\n", JSON.stringify(r));
  assert.match(r.stderr, /usage: docx2txt .*usage: docxfill .*not a \.zip archive/s);
});

await check("a contract is read as text, with its clause numbers, and with its changes", async () => {
  for (const name of ["contract.docx", "contract.txt", "contract.changes.txt", "libreoffice.docx", "libreoffice.txt"]) await put(`/work/${name}`, data(name));
  const r = await exec(
    "cd /work; docx2txt contract.docx | cmp - contract.txt && echo text; docx2txt --changes --comments contract.docx | cmp - contract.changes.txt && echo changes; " +
      "docx2txt libreoffice.docx | cmp - libreoffice.txt && echo libreoffice; docx2txt contract.docx | grep -n '^## 2\\.2'; docx2txt --changes contract.docx | grep -c '\\[-'",
  );
  assert.equal(r.stdout, "text\nchanges\nlibreoffice\n12:## 2.2 The Buyer shall pay within 45 days. Moved here.\n1\n", JSON.stringify(r));
  console.log(`     ${millions(r)} for five readings`);
});

await check("a template is filled, the result is a sound archive of sound XML, and reads as expected", async () => {
  for (const name of ["template.docx", "template.values", "template.filled.txt"]) await put(`/work/${name}`, data(name));
  const refused = await exec("cd /work; docxfill --list template.docx | tr '\\n' ' '; docxfill template.docx out.docx --values template.values; echo \" $?\"; ls out.docx 2>/dev/null | wc -l");
  assert.equal(refused.stdout, "address date fee other.party party role-2 title unit unknown  1\n0\n", JSON.stringify(refused));
  assert.match(refused.stderr, /no value for title, unknown; nothing was written/);
  const filled = await exec(
    "cd /work; docxfill template.docx out.docx --values template.values --keep-missing 'title=The \"Deal\"' && docx2txt out.docx | cmp - template.filled.txt && echo same; " +
      "unzip -p out.docx > /dev/null && echo unzipped; " +
      "python3 -c 'import zipfile, xml.dom.minidom as m; z = zipfile.ZipFile(\"out.docx\"); print(z.testzip(), len([m.parseString(z.read(n)) for n in z.namelist()]))'",
  );
  assert.equal(filled.stdout, "filled 14 placeholders\nsame\nunzipped\nNone 6\n", JSON.stringify(filled));
});

await check("two versions of a document are compared by paragraph", async () => {
  const r = await exec(
    "cd /work; docxfill template.docx v1.docx --keep-missing fee=1,000 unit=month > /dev/null; docxfill template.docx v2.docx --keep-missing fee=1,200 unit=month > /dev/null; " +
      "docx2txt v1.docx > v1.txt; docx2txt v2.docx > v2.txt; diff v1.txt v2.txt | grep '^[-+]|'",
  );
  assert.equal(r.stdout, "-| Fee | 1,000 per month |\n+| Fee | 1,200 per month |\n", JSON.stringify(r));
});

await check("docxedit changes the text of a document, and pptx2txt reads a presentation", async () => {
  await put("/usr/local/bin/docxedit", program("docxedit"), "755");
  await put("/usr/local/bin/pptx2txt", program("pptx2txt"), "755");
  for (const name of ["deck.pptx", "deck.notes.txt"]) await put(`/work/${name}`, data(name));
  const r = await exec(
    "cd /work; docxedit --list libreoffice.docx | sed -n 4p; " +
      "docxedit libreoffice.docx edited.docx --replace 'shall deliver' 'must deliver' --replace '{{supplier}}' 'Beta GmbH' --delete 6 --insert-after 7 'The Client may terminate.' && " +
      "docx2txt edited.docx | sed -n '2p;4,7p'; docxedit libreoffice.docx no.docx --replace '{{fee}}' x; echo $?; ls no.docx 2>/dev/null | wc -l; " +
      "unzip -p edited.docx > /dev/null && echo unzipped; pptx2txt --notes deck.pptx | cmp - deck.notes.txt && echo deck",
  );
  assert.equal(
    r.stdout,
    "4\tThe Supplier shall deliver.\nreplaced 2, set 0, deleted 1, emptied 0, inserted 1\nBetween {{client}} and Beta GmbH, dated {{date}}.\n" +
      "1. The Supplier must deliver.\n1. On time\n2. The Client shall pay {{fee}}.\n3. The Client may terminate.\n1\n0\nunzipped\ndeck\n",
    JSON.stringify(r),
  );
  assert.match(r.stderr, /is in the document 2 times; nothing was written/);
  console.log(`     ${millions(r)}`);
});

await check("docxedit tracks changes, comments, formats, and adds a row; md2docx writes a document", async () => {
  await put("/usr/local/bin/md2docx", program("md2docx"), "755");
  for (const name of ["memo.md", "memo.txt", "tracked.txt", "tracked.changes.txt"]) await put(`/work/${name}`, data(name));
  const r = await exec(
    "cd /work; docxedit libreoffice.docx tracked.docx --track --author 'A. Lawyer' --date 2026-12-17 --replace 'shall deliver' 'must deliver' --replace '{{supplier}}' 'Beta GmbH' " +
      "--set 5 Promptly --delete 6 --insert-after 7 'The Client may terminate.' --comment 4 'Is \"must\" agreed?' --add-row 10 'Cable|€ 5' --delete-row 12 && " +
      "docx2txt tracked.docx | cmp - tracked.txt && docx2txt --changes --comments tracked.docx | cmp - tracked.changes.txt && echo tracked; " +
      "unzip -p tracked.docx > /dev/null && echo unzipped; docxedit tracked.docx no.docx --track --replace 'Beta GmbH' x; echo $?; " +
      "docxedit libreoffice.docx looks.docx --bold 'Supplier shall' --style 13 'Heading 2' --highlight Obligations && docx2txt looks.docx | tail -1; " +
      "unzip -p looks.docx word/document.xml | grep -c '<w:b/></w:rPr><w:t xml:space=\"preserve\">Supplier shall</w:t>'; " +
      "md2docx --number-headings --page-numbers memo.md memo.docx && docx2txt memo.docx | cmp - memo.txt && echo memo; " +
      "printf '# Note\\n\\nShort **text**.\\n' | md2docx - note.docx && docx2txt note.docx",
  );
  assert.equal(
    r.stdout,
    "replaced 2, set 1, deleted 1, emptied 0, inserted 1, commented 1, rows added 1, rows deleted 1, as tracked changes\ntracked\nunzipped\n1\n" +
      "replaced 0, set 0, deleted 0, emptied 0, inserted 0, formatted 2, styled 1\n## Café “quoted” text.\n1\n" +
      "wrote 28 paragraphs\nmemo\nwrote 2 paragraphs\n# Note\nShort text.\n",
    JSON.stringify(r),
  );
  assert.match(r.stderr, /it is in a tracked change already/);
  console.log(`     ${millions(r)}`);
});

await check("docxfill writes a row and a block for every item of a list; md2pptx writes a presentation", async () => {
  await put("/usr/local/bin/md2pptx", program("md2pptx"), "755");
  for (const name of ["invoice.docx", "items.csv", "parties.csv", "slides.md", "slides.txt"]) await put(`/work/${name}`, data(name));
  const r = await exec(
    "cd /work; docxfill invoice.docx invoice.out.docx --rows items items.csv --rows parties parties.csv number=2026-041 'client=Acme Ltd' currency=EUR total=2,181.00 && " +
      "docx2txt invoice.out.docx | sed -n '3,6p;8,10p'; unzip -p invoice.out.docx > /dev/null && echo unzipped; " +
      "docxfill invoice.docx no.docx --rows items parties.csv --keep-missing; echo $?; ls no.docx 2>/dev/null | wc -l; " +
      "md2pptx slides.md slides.pptx && pptx2txt --notes slides.pptx | cmp - slides.txt && echo slides; unzip -p slides.pptx > /dev/null && echo unzipped; " +
      "printf '# One\\n\\n- point\\n\\nNote: say it\\n' | md2pptx --4x3 - one.pptx && pptx2txt --notes one.pptx",
  );
  assert.equal(
    r.stdout,
    "filled 22 placeholders; wrote rows and blocks 5 times for 5 items\nParty: Acme Ltd, of London\n(the \"Client\")\nParty: Beta GmbH, of Berlin\n(the \"Supplier\")\n" +
      "| Licence, annual | 1 | 1,200.00 EUR |\n| Support & <care> | 12 | 80.50 EUR |\n| Cable | 3 | 5 EUR |\nunzipped\n1\n0\n" +
      "wrote 6 slides\nslides\nunzipped\nwrote 1 slides\n# Slide 1\n## One\npoint\nNote: say it\n",
    JSON.stringify(r),
  );
  assert.match(r.stderr, /the list items has no column "qty"/);
  console.log(`     ${millions(r)}`);
});

await check("docxedit accepts and rejects tracked changes, and puts a comment on some words", async () => {
  const r = await exec(
    "cd /work; docxedit tracked.docx accepted.docx --accept-all && docx2txt --changes accepted.docx | cmp - tracked.txt && echo accepted; " +
      "docxedit tracked.docx rejected.docx --reject-all && docx2txt libreoffice.docx > before.txt && docx2txt --changes rejected.docx | cmp - before.txt && echo rejected; " +
      "unzip -p accepted.docx > /dev/null && unzip -p rejected.docx > /dev/null && echo unzipped; " +
      "docxedit tracked.docx noted.docx --author Rev --comment-on 'Client shall pay' 'When?' && docx2txt --comments noted.docx | grep -c 'pay\\[c[0-9]*\\]\\|Rev: When?'; " +
      "docxedit tracked.docx no.docx --accept-all --bold x; echo $?",
  );
  assert.equal(
    r.stdout,
    "accepted 16 tracked changes\naccepted\nrejected 16 tracked changes\nrejected\nunzipped\n" +
      "replaced 0, set 0, deleted 0, emptied 0, inserted 0, commented 1\n2\n1\n",
    JSON.stringify(r),
  );
  assert.match(r.stderr, /goes in a command of its own/);
  console.log(`     ${millions(r)}`);
});

await check("md2docx writes a report with pictures, charts and numbered captions", async () => {
  for (const name of ["logo.png", "photo.jpg"]) await put(`/work/${name}`, data(name));
  const r = await exec(
    "cd /work; printf '# Report\\n\\n![The site](photo.jpg)\\n\\n![The mark](logo.png){width=4cm}\\n\\n" +
      "```chart column; x=A; y=B; labels; trend; caption=Units by region\\nRegion,Units\\nNorth,120\\nSouth,300\\nEast,45\\n```\\n' > report.md; " +
      "md2docx report.md report.docx && docx2txt report.docx | grep Figure; " +
      "unzip -l report.docx | grep -c -E 'media/image[12]\\.(png|jpeg)|charts/chart1.xml'; " +
      "unzip -p report.docx word/media/image2.png | cmp - logo.png && echo same; " +
      "unzip -p report.docx word/charts/chart1.xml | grep -o '<c:pt idx=\"1\"><c:v>300</c:v></c:pt>'; " +
      "unzip -p report.docx word/embeddings/Microsoft_Excel_Worksheet1.xlsx > book.xlsx && xlsx2csv book.xlsx; " +
      "python3 -c 'import zipfile, xml.dom.minidom as m; z = zipfile.ZipFile(\"report.docx\"); print(z.testzip(), len([m.parseString(z.read(n)) for n in z.namelist() if n.endswith((\"xml\", \"rels\"))]))'; " +
      "printf 'GIF89a' > a.gif; printf '![x](a.gif)\\n' | md2docx - no.docx; echo $?",
  );
  assert.equal(
    r.stdout,
    "wrote 7 paragraphs, 2 pictures and 1 charts\nFigure 1: The site\nFigure 2: The mark\nFigure 3: Units by region\n3\nsame\n" +
      '<c:pt idx="1"><c:v>300</c:v></c:pt>\nRegion,Units\nNorth,120\nSouth,300\nEast,45\nNone 8\n1\n',
    JSON.stringify(r),
  );
  assert.match(r.stderr, /a.gif is not a PNG or a JPEG/);
  console.log(`     ${millions(r)}`);
});

await check("md2docx writes tables with a look, a list of headings, a header and a footer", async () => {
  const r = await exec(
    "cd /work; printf '[[toc]]\\n\\n# One\\n\\n{table: style=bands; header; widths=3,1; caption=Sales}\\n| Item | Units |\\n| A | 1,200 |\\n| B | 30 |\\n\\n## Two\\n' > looks.md; " +
      "md2docx --header 'Report 2026' --footer 'Page {page} of {pages}' --landscape --margins 2cm looks.md looks.docx && docx2txt looks.docx; " +
      "unzip -p looks.docx word/document.xml | grep -o -E 'w:orient=\"landscape\"|<w:tblHeader/>|w:fill=\"F2F2F2\"|<w:gridCol w:w=\"10928\"/>|TOC \\\\o|<w:jc w:val=\"right\"/>' | sort | uniq -c | tr -s ' '; " +
      "unzip -p looks.docx word/footer1.xml | grep -o -E ' (PAGE|NUMPAGES) ' | tr -d '\\n'; echo; unzip -p looks.docx word/header1.xml | grep -c 'Report 2026'; " +
      "python3 -c 'import zipfile, xml.dom.minidom as m; z = zipfile.ZipFile(\"looks.docx\"); print(z.testzip(), len([m.parseString(z.read(n)) for n in z.namelist() if n.endswith((\"xml\", \"rels\"))]))'; " +
      "printf '{table: colour=red}\\n| a |\\n' | md2docx - no.docx; echo $?; md2docx --page-numbers --footer x looks.md no.docx; echo $?",
  );
  assert.equal(
    r.stdout,
    "wrote 12 paragraphs\nOne\nTwo\n# One\nTable 1: Sales\n| Item | Units |\n| A | 1,200 |\n| B | 30 |\n\n## Two\n" +
      ' 1 <w:gridCol w:w="10928"/>\n 3 <w:jc w:val="right"/>\n 1 <w:tblHeader/>\n 1 TOC \\o\n 2 w:fill="F2F2F2"\n 1 w:orient="landscape"\n' +
      " PAGE  NUMPAGES \n1\nNone 8\n1\n1\n",
    JSON.stringify(r),
  );
  assert.match(r.stderr, /"colour=red" is not said of a table/);
  assert.match(r.stderr, /say one of the two/);
  console.log(`     ${millions(r)}`);
});

await check("md2pptx puts pictures and charts on slides", async () => {
  const r = await exec(
    "cd /work; printf '# Units\\n\\n- South leads\\n\\n```chart column; x=A; y=B; caption=Units by region\\nRegion,Units\\nNorth,120\\nSouth,300\\n```\\n\\n# Site\\n\\n![The site](photo.jpg)\\n\\n![The mark](logo.png){width=4cm}\\n' > deck.md; " +
      "md2pptx deck.md pictures.pptx && pptx2txt pictures.pptx; " +
      "unzip -l pictures.pptx | grep -c -E 'media/image[12]\\.(png|jpeg)|charts/chart1.xml'; " +
      "unzip -p pictures.pptx ppt/media/image2.png | cmp - logo.png && echo same; " +
      "unzip -p pictures.pptx ppt/slides/slide1.xml | grep -o -E '<p:xfrm><a:off x=\"6248400\" y=\"1600200\"/>|r:id=\"rIdChart1\"'; " +
      "unzip -p pictures.pptx ppt/embeddings/Microsoft_Excel_Worksheet1.xlsx > deck.xlsx && xlsx2csv deck.xlsx; " +
      "python3 -c 'import zipfile, xml.dom.minidom as m; z = zipfile.ZipFile(\"pictures.pptx\"); print(z.testzip(), len([m.parseString(z.read(n)) for n in z.namelist() if n.endswith((\"xml\", \"rels\"))]))'; " +
      "printf 'GIF89a' > a.gif; printf '# A\\n\\n![x](a.gif)\\n' | md2pptx - no.pptx; echo $?",
  );
  assert.equal(
    r.stdout,
    "wrote 2 slides, 2 pictures and 1 charts\n# Slide 1\n## Units\nSouth leads\nUnits by region\n\n# Slide 2\n## Site\nThe site\nThe mark\n" +
      '3\nsame\n<p:xfrm><a:off x="6248400" y="1600200"/>\nr:id="rIdChart1"\nRegion,Units\nNorth,120\nSouth,300\nNone 17\n1\n',
    JSON.stringify(r),
  );
  assert.match(r.stderr, /line 3: a.gif is not a PNG or a JPEG/);
  console.log(`     ${millions(r)}`);
});

// What this test made is deleted (specification §5.13).
await fetch(`${base}/${box}`, { method: "DELETE", headers });
console.log(`${passed} checks passed`);
