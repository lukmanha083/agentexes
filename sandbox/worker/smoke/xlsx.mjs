// Smoke test of the guest programs `xlsx2csv` (specification §5.15),
// `csv2xlsx` (§5.17), `xlsxedit` (§5.18) and `xlsxcalc` (§5.23): each
// program is written into a new sandbox as a file and turns spreadsheets
// into CSV there. Build it first: scripts/build-guest.sh
// Run: cd worker && wrangler dev --local --port 8799
//      node worker/smoke/xlsx.mjs http://localhost:8799
// The Worker's token is read from worker/.dev.vars. The spreadsheets are
// those of the program's own tests (crates/guest-office/tests/data).

import assert from "node:assert/strict";
import { readFileSync } from "node:fs";

const base = process.argv[2];
if (!base) {
  console.error("usage: node worker/smoke/xlsx.mjs <URL of the Worker>");
  process.exit(2);
}
const secret = readFileSync(new URL("../.dev.vars", import.meta.url), "utf8")
  .match(/^SANDBOX_TOKEN=(.*)$/m)[1]
  .trim();
const program = readFileSync(new URL("../guest/xlsx2csv", import.meta.url));
const data = (name) => readFileSync(new URL(`../../crates/guest-office/tests/data/${name}`, import.meta.url));
const box = `xlsx-${Date.now()}`;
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
const millions = (r) => `${Math.round(r.instructions / 1e6)} million instructions`;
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

await check("the program is written into the sandbox and runs", async () => {
  await put("/usr/local/bin/xlsx2csv", program, "755");
  const r = await exec("xlsx2csv; echo $?; xlsx2csv /etc/passwd; echo $?; transfer > /dev/null && echo host commands kept");
  assert.equal(r.stdout, "2\n1\nhost commands kept\n", JSON.stringify(r));
  assert.match(r.stderr, /^usage: xlsx2csv \[--rows .*not a \.zip archive/s);
});

await check("every kind of cell becomes the CSV the program's own tests expect", async () => {
  for (const name of ["kinds.xlsx", "kinds.csv", "kinds.second.csv", "stored.xlsx", "stored.csv"]) await put(`/work/${name}`, data(name));
  const r = await exec(
    "cd /work; xlsx2csv kinds.xlsx | cmp - kinds.csv && echo kinds; xlsx2csv kinds.xlsx 'Second sheet' | cmp - kinds.second.csv && echo second; " +
      "xlsx2csv stored.xlsx | cmp - stored.csv && echo stored; xlsx2csv --sheets kinds.xlsx; xlsx2csv kinds.xlsx | sed -n 4p",
  );
  assert.equal(
    r.stdout,
    "kinds\nsecond\nstored\nfirst\nSecond sheet\n2026-12-17,2026-12-17 08:30:00,18:00:00,46373,1900-01-01,1900-02-28,1900-03-01\n",
    JSON.stringify(r),
  );
});

await check("6,000 rows are converted, and then are data for awk and sqlite3", async () => {
  await put("/work/many.xlsx", data("many.xlsx"));
  await put("/work/many.csv", data("many.csv"));
  const converted = await exec("cd /work; xlsx2csv many.xlsx > out.csv; cmp out.csv many.csv && wc -l < out.csv");
  assert.equal(converted.stdout, "6000\n", JSON.stringify(converted));
  const summed = await exec("xlsx2csv /work/many.xlsx | awk -F, '{ s += $1 } END { print NR, s }'");
  assert.equal(summed.stdout, "6000 18003000\n");
  const script =
    "import csv, sqlite3\n" +
    'd = sqlite3.connect(":memory:")\n' +
    'd.execute("create table t (n integer, word text, x real)")\n' +
    'd.executemany("insert into t values (?, ?, ?)", csv.reader(open("/work/out.csv")))\n' +
    'print(d.execute("select count(*), sum(n), max(length(word)) from t where n % 2 = 0").fetchone())\n';
  const queried = await exec(`cat > /work/q.py <<'PY'\n${script}PY\npython3 /work/q.py`);
  assert.equal(queried.stdout, "(3000, 9003000, 46)\n", JSON.stringify(queried));
  console.log(`     convert ${millions(converted)}, awk ${millions(summed)}, sqlite3 ${millions(queried)}`);
});

await check("csv2xlsx writes a workbook that xlsx2csv, unzip and Python read", async () => {
  await put("/usr/local/bin/csv2xlsx", readFileSync(new URL("../guest/csv2xlsx", import.meta.url)), "755");
  await put("/work/sales.csv", data("sales.csv"));
  const r = await exec(
    "cd /work; csv2xlsx --header --formulas book.xlsx sales.csv --sheet Rows out.csv && xlsx2csv --sheets book.xlsx && xlsx2csv book.xlsx | sed -n 2p && " +
      "xlsx2csv book.xlsx Rows | cmp - out.csv && echo same; unzip -p book.xlsx > /dev/null && echo unzipped; " +
      "python3 -c 'import zipfile, xml.dom.minidom as m; z = zipfile.ZipFile(\"book.xlsx\"); print(z.testzip(), len([m.parseString(z.read(n)) for n in z.namelist() if n != \"xl/worksheets/sheet2.xml\"]), b\"<f>D2*E2</f>\" in z.read(\"xl/worksheets/sheet1.xml\"))'",
  );
  assert.equal(
    r.stdout,
    'wrote 6005 rows in 2 sheets\nsales\nRows\n2026-12-17,2026-12-17 08:30:00,"Widget ""A"", large & <new>",19.99,3,,TRUE,007\nsame\nunzipped\nNone 6 True\n',
    JSON.stringify(r),
  );
  console.log(`     ${millions(r)}`);
});

await check("xlsxedit changes cells, adds a column, rows and a sheet, and keeps the rest", async () => {
  await put("/usr/local/bin/xlsxedit", readFileSync(new URL("../guest/xlsxedit", import.meta.url)), "755");
  await put("/work/budget.xlsx", data("budget.xlsx"));
  const r = await exec(
    "cd /work; printf 'Note\\nfixed\\nvaries\\n' > col.txt; printf 'Water,2026-03-31,30,12,=C6*D6\\n' > rows.csv; " +
      "xlsxedit budget.xlsx edited.xlsx --formulas C2=1300 'A3=Power & gas' --column F col.txt --rows rows.csv --add-sheet Rows out.csv && " +
      "xlsx2csv edited.xlsx && xlsx2csv --sheets edited.xlsx | tr '\\n' ' ' && xlsx2csv edited.xlsx Rows | cmp - out.csv && echo same; " +
      "unzip -p edited.xlsx > /dev/null && echo unzipped; unzip -p budget.xlsx xl/theme/theme1.xml | md5sum | cut -c1-32; unzip -p edited.xlsx xl/theme/theme1.xml | md5sum | cut -c1-32",
  );
  const lines = r.stdout.split("\n");
  assert.equal(
    lines.slice(0, 9).join("\n"),
    "set 5 cells, added 1 rows and 1 sheets\nItem,Due,Price,Qty,Total,Note\nRent,2026-01-31,1300,12,,fixed\nPower & gas,2026-02-28,80.5,12,,varies\nSum,,,,\nWater,2026-03-31,30,12,\nBudget Summary Rows same\nunzipped\n" + lines[9],
    JSON.stringify(r),
  );
  console.log(`     ${millions(r)}`);
});

await check("csv2xlsx gives cells their looks: styles, a merged range, a width, a filter", async () => {
  await put("/work/report.csv", data("report.csv"));
  const r = await exec(
    "cd /work; csv2xlsx --formulas styled.xlsx --merge A1:D1 --style '1=bold,center,fill=DDEBF7' --style 'C=format=#,##0.00' --style 'D3:D99=italic,format=0.0%' --width A=24 --filter report.csv && " +
      "xlsx2csv styled.xlsx | sed -n 3p; unzip -p styled.xlsx xl/styles.xml | grep -c 'formatCode=\"0.0%\"'; " +
      "unzip -p styled.xlsx xl/worksheets/sheet1.xml | grep -o '<autoFilter.*'; csv2xlsx no.xlsx --style A1=shiny report.csv; echo $?",
  );
  assert.equal(
    r.stdout,
    'wrote 5 rows in 1 sheets\nRent,2026-01-31,1200,0.25\n1\n<autoFilter ref="A1:D5"/><mergeCells count="1"><mergeCell ref="A1:D1"/></mergeCells></worksheet>\n1\n',
    JSON.stringify(r),
  );
});

await check("xlsxedit gives cells of a workbook that exists a look, and merges a range", async () => {
  const r = await exec(
    "cd /work; xlsxedit budget.xlsx looks.xlsx --style 'A1:F1=fill=1F4E78,color=FFFFFF,center' --style 'B=format=#,##0.00' --merge H2:I3 H2=Note && " +
      "xlsx2csv looks.xlsx | sed -n 2p; unzip -p looks.xlsx xl/worksheets/sheet1.xml | grep -o '<mergeCells>.*</mergeCells>'; " +
      "unzip -p looks.xlsx xl/styles.xml | grep -c 'FF1F4E78'; unzip -p looks.xlsx > /dev/null && echo unzipped; " +
      "xlsxedit looks.xlsx no.xlsx --merge I3:J4; echo $?; ls no.xlsx 2>/dev/null | wc -l",
  );
  assert.equal(
    r.stdout,
    'set 1 cells, added 0 rows and 0 sheets, styled 8 cells, merged 1 ranges\nRent,2026-01-31,1200,12,,,,Note\n<mergeCells><mergeCell ref="H2:I3"/></mergeCells>\n1\nunzipped\n1\n0\n',
    JSON.stringify(r),
  );
  assert.match(r.stderr, /I3:J4 cannot be merged: H2:I3 is merged already/);
  console.log(`     ${millions(r)}`);
});

await check("xlsx2csv prints rows in parts, and xlsxedit gives a sheet another name", async () => {
  const r = await exec(
    "cd /work; xlsx2csv many.xlsx > whole.csv; (xlsx2csv --rows 1-3000 many.xlsx; xlsx2csv many.xlsx --rows 3001-9999999) | cmp - whole.csv && echo parts; " +
      "xlsx2csv --rows 1,6000 many.xlsx | wc -l; xlsxedit budget.xlsx named.xlsx --rename-sheet Summary Overview && xlsx2csv --sheets named.xlsx; " +
      "xlsxedit budget.xlsx no.xlsx --rename-sheet Budget Costs; echo $?",
  );
  assert.equal(r.stdout, "parts\n2\nset 0 cells, added 0 rows and 0 sheets, renamed 1 sheets\nBudget\nOverview\n1\n", JSON.stringify(r));
  assert.match(r.stderr, /the sheet "Budget" is named in xl\/worksheets\/sheet2.xml/);
});

await check("xlsxedit sorts the rows of a sheet, and takes a sheet out", async () => {
  await put("/work/three.xlsx", data("three.xlsx"));
  const r = await exec(
    "cd /work; xlsxedit three.xlsx sorted.xlsx --sheet Data --header --sort B:desc --sort A && xlsx2csv sorted.xlsx Data; " +
      "xlsxedit three.xlsx less.xlsx --delete-sheet 'Print me' && xlsx2csv --sheets less.xlsx && unzip -p less.xlsx > /dev/null && echo unzipped; " +
      "xlsxedit budget.xlsx no.xlsx --sort A; echo $?; xlsxedit budget.xlsx no.xlsx --delete-sheet Budget; echo $?; ls no.xlsx 2>/dev/null | wc -l",
  );
  assert.equal(
    r.stdout,
    "set 0 cells, added 0 rows and 0 sheets, sorted 3 rows\nName,Qty\nApple,10\nfig,3\npear,3\n" +
      "set 0 cells, added 0 rows and 0 sheets, deleted 1 sheets\nNotes\nData\nunzipped\n1\n1\n0\n",
    JSON.stringify(r),
  );
  assert.match(r.stderr, /which sorting its rows would make wrong/);
  assert.match(r.stderr, /the sheet "Budget" is named in xl\/worksheets\/sheet2.xml .*it stays/);
});

await check("xlsxcalc computes the formulas of a workbook, and leaves what it is not sure of", async () => {
  await put("/usr/local/bin/xlsxcalc", readFileSync(new URL("../guest/xlsxcalc", import.meta.url)), "755");
  await put("/work/formulas.xlsx", data("formulas.xlsx"));
  await put("/work/calc.xlsx", data("calc.xlsx"));
  // 279 formulas as LibreOffice computed them, by the rules of Excel and
  // by those of LibreOffice (--as), which agree on these; then a value is changed,
  // which takes the results out, and they are computed anew.
  const wrote = "LibreOffice wrote this workbook; the results are Excel's (--as libreoffice for LibreOffice's)\n";
  const r = await exec(
    "cd /work; xlsxcalc --check formulas.xlsx --date 2026-12-17; xlsxcalc --check formulas.xlsx --date 2026-12-17 --as libreoffice; " +
      "xlsxedit formulas.xlsx edited.xlsx --sheet Data C2=1120 > /dev/null && xlsx2csv edited.xlsx | grep -F ',Data!C2+Data!C3'; " +
      "xlsxcalc edited.xlsx computed.xlsx --date 2026-12-17 && xlsx2csv computed.xlsx | grep -F -e ',Data!C2+Data!C3' -e ',SUM(Data!C:C)'; " +
      "xlsxcalc calc.xlsx out.xlsx | head -3; xlsx2csv out.xlsx | sed -n '4p;6p;8p'; xlsxcalc --check calc.xlsx > /dev/null; echo $?",
  );
  assert.equal(
    r.stdout,
    wrote + "checked 279 formulas in 1 sheets: all as the file has them\n" +
      "checked 279 formulas in 1 sheets by the rules of LibreOffice: all as the file has them\n" +
      ",Data!C2+Data!C3\ncomputed 279 formulas in 1 sheets\n" + wrote + "1200,Data!C2+Data!C3\n1765,SUM(Data!C:C)\n" +
      "computed 20 formulas in 1 sheets\nnot computed: 9 formulas, and 4 that use them; they have no value in the result\n" +
      "  Calc!B5: a formula that needs its own result (a circular reference)\n45,90,101\n,,1\nTRUE,22,#NUM!\n1\n",
    JSON.stringify(r),
  );
  console.log(`     ${millions(r)}`);
});

await check("xlsxedit puts rows into a sheet and takes rows out, and the formulas follow", async () => {
  await put("/work/rows.xlsx", data("rows.xlsx"));
  await put("/work/parts.xlsx", data("parts.xlsx"));
  // Formulas of two sheets, a named range, merged cells and rules name
  // the rows that move: computed afterwards, every result is as it was.
  const r = await exec(
    "cd /work; xlsxedit rows.xlsx more.xlsx --insert-rows 5:6 && xlsxcalc more.xlsx computed.xlsx | head -1 && xlsx2csv computed.xlsx 'Sum up' | tr '\\n' ' '; echo; " +
      "unzip -p more.xlsx xl/worksheets/sheet1.xml | grep -o -E '<f>SUM.B2:B11.</f>|<mergeCell ref=\"E2:E10\"/>|<autoFilter ref=\"A1:C11\"/>'; " +
      "xlsxedit more.xlsx back.xlsx --delete-rows 5:6 && xlsxcalc --check back.xlsx | head -1; xlsxedit rows.xlsx less.xlsx --delete-rows 5:6; " +
      "xlsxedit parts.xlsx chart.xlsx --insert-rows 2 && unzip -p chart.xlsx xl/charts/chart1.xml | grep -o '<c:f>[^<]*</c:f>'",
  );
  assert.equal(
    r.stdout,
    "set 0 cells, added 0 rows and 0 sheets, put in 2 rows at row 5\ncomputed 25 formulas in 2 sheets\n360,720 11,22 21,42 31 360 1210 40,40 \n" +
      '<f>SUM(B2:B11)</f>\n<autoFilter ref="A1:C11"/>\n<mergeCell ref="E2:E10"/>\n' +
      "set 0 cells, added 0 rows and 0 sheets, took out 2 rows at row 5\nchecked 0 formulas in 2 sheets: all as the file has them; 25 have no result in the file\n" +
      "set 0 cells, added 0 rows and 0 sheets, took out 2 rows at row 5; 8 references were to nothing but those rows and are #REF! now, the first in Data!B10\n" +
      // A chart that shows the rows shows the larger range.
      "set 0 cells, added 0 rows and 0 sheets, put in 1 rows at row 2\n<c:f>Data!$A$1:$A$4</c:f>\n",
    JSON.stringify(r),
  );
  console.log(`     ${millions(r)}`);
});

await check("csv2xlsx writes conditional formats and charts, and xlsxedit moves both with the rows", async () => {
  const r = await exec(
    "cd /work; printf 'Region,Units,Revenue\\nNorth,120,2400\\nSouth,300,6100\\nEast,45,900\\nWest,210,4300\\n' > regions.csv; " +
      "csv2xlsx --header charts.xlsx --when B2:B5 '>200' fill=FFC7CE --when A2:C5 'formula:$C2>$B2*20' bold --when C2:C5 bar 638EC6 " +
      "--chart 'column; x=A; y=B,C; title=Units and revenue' --chart 'pie; x=A; y=B; at=J2' --chart 'scatter; x=B; y=C; at=J20' regions.csv && " +
      "unzip -l charts.xlsx | grep -c -E 'charts/chart[123].xml|drawings/drawing1.xml|_rels/sheet1.xml.rels'; " +
      "python3 -c 'import zipfile, xml.dom.minidom as m; z = zipfile.ZipFile(\"charts.xlsx\"); print(z.testzip(), len([m.parseString(z.read(n)) for n in z.namelist()]))'; " +
      "xlsxedit charts.xlsx less.xlsx --delete-rows 2 && unzip -p less.xlsx xl/charts/chart2.xml | grep -o -E '<c:f>[^<]*</c:f>' | tr '\\n' ' '; echo; " +
      "unzip -p less.xlsx xl/worksheets/sheet1.xml | grep -o -E 'sqref=\"A2:C4\"|<formula>[^<]*C2[^<]*</formula>'; " +
      "unzip -p less.xlsx xl/drawings/drawing1.xml | grep -o -E '<xdr:row>[0-9]*</xdr:row>' | tr -d '\\n'; echo; csv2xlsx no.xlsx --chart 'cake; y=B' regions.csv; echo $?",
  );
  assert.equal(
    r.stdout,
    "wrote 5 rows in 1 sheets, 3 charts\n5\nNone 12\nset 0 cells, added 0 rows and 0 sheets, took out 1 rows at row 2\n" +
      "<c:f>'regions'!$B$1</c:f> <c:f>'regions'!$A$2:$A$4</c:f> <c:f>'regions'!$B$2:$B$4</c:f> \n" +
      'sqref="A2:C4"\n<formula>$C2&gt;$B2*20</formula>\n' +
      "<xdr:row>1</xdr:row><xdr:row>15</xdr:row><xdr:row>1</xdr:row><xdr:row>15</xdr:row><xdr:row>18</xdr:row><xdr:row>33</xdr:row>\n1\n",
    JSON.stringify(r),
  );
  assert.match(r.stderr, /"cake" is no kind of chart/);
  console.log(`     ${millions(r)}`);
});

await check("xlsxedit adds a chart and a condition to a workbook, rows added are taken in, and a charted sheet is sorted", async () => {
  const r = await exec(
    "cd /work; xlsxedit charts.xlsx added.xlsx --header --when A2:C5 'formula:$B2<100' italic " +
      "--chart 'column; x=A; y=B,C; line=C; right=C; labels; colors=1F77B4,D62728; at=A30' && " +
      "unzip -l added.xlsx | grep -c 'charts/chart[1234].xml'; " +
      "python3 -c 'import zipfile, xml.dom.minidom as m; z = zipfile.ZipFile(\"added.xlsx\"); print(z.testzip(), len([m.parseString(z.read(n)) for n in z.namelist()]))'; " +
      "unzip -p added.xlsx xl/charts/chart4.xml | grep -o -E '<c:(bar|line)Chart>|<c:crosses val=.max./>' | tr '\\n' ' '; echo; " +
      "printf 'Middle,500,9000\\nCoast,50,1000\\n' > more.csv; xlsxedit added.xlsx grown.xlsx --rows more.csv --extend && " +
      "unzip -p grown.xlsx xl/charts/chart1.xml | grep -o -E '<c:f>[^<]*C[^<]*</c:f>' | tail -1; " +
      "unzip -p grown.xlsx xl/worksheets/sheet1.xml | grep -o -E 'sqref=\"A2:C7\"' | sort -u; " +
      "xlsxedit grown.xlsx sorted.xlsx --header --sort B:desc && xlsx2csv sorted.xlsx | sed -n 2p; xlsxedit charts.xlsx no.xlsx --chart 'column; y=B' B2=1; echo $?",
  );
  assert.equal(
    r.stdout,
    'added 1 conditional formats and 1 charts to the sheet "regions"\n4\nNone 13\n<c:barChart> <c:lineChart> <c:crosses val="max"/> \n' +
      "set 0 cells, added 2 rows and 0 sheets; what ended at row 5 takes the new rows in\n<c:f>'regions'!$C$2:$C$7</c:f>\n" +
      'sqref="A2:C7"\nset 0 cells, added 0 rows and 0 sheets, sorted 6 rows\nMiddle,500,9000\n1\n',
    JSON.stringify(r),
  );
  assert.match(r.stderr, /go in a command of their own/);
  console.log(`     ${millions(r)}`);
});

await check("trend lines, icons and bars of one colour are written, follow the rows, and a sheet goes with its charts", async () => {
  const r = await exec(
    "cd /work; printf 'Item,Change\\nA,-40\\nB,25\\nC,60\\n' > chg.csv; " +
      "csv2xlsx --header newer.xlsx --sheet One --chart 'scatter; x=A; y=B; trend' --when A2:A4 icons 3Arrows " +
      "--when B2:B4 bar '5B9BD5,solid,negative=FF0000' chg.csv --sheet Two --chart 'bar; x=A; y=B' chg.csv && " +
      "xlsxedit newer.xlsx newer2.xlsx --sheet Two --when B2:B4 bar '63BE7B,solid,min=0' --when B2:B4 icons 5Rating:reverse && " +
      "xlsxedit newer2.xlsx newer3.xlsx --sheet Two --insert-rows 3 && " +
      "unzip -p newer3.xlsx xl/worksheets/sheet2.xml | grep -o -E '<xm:sqref>[^<]*|iconSet=\"[^\"]*\" reverse' | tr '\n' ' '; echo; " +
      "unzip -p newer3.xlsx xl/charts/chart1.xml | grep -c '<c:trendlineType val=\"linear\"/>'; " +
      "xlsxedit newer3.xlsx newer4.xlsx --delete-sheet One && unzip -l newer4.xlsx | grep -c -E 'chart|drawing'; " +
      "python3 -c 'import zipfile, xml.dom.minidom as m; z = zipfile.ZipFile(\"newer4.xlsx\"); print(z.testzip(), len([m.parseString(z.read(n)) for n in z.namelist()]))'; " +
      "xlsx2csv newer4.xlsx | sed -n 2p",
  );
  assert.equal(
    r.stdout,
    "wrote 8 rows in 2 sheets, 2 charts\n" +
      'added 2 conditional formats and 0 charts to the sheet "Two"\n' +
      "set 0 cells, added 0 rows and 0 sheets, put in 1 rows at row 3\n" +
      'iconSet="5Rating" reverse <xm:sqref>B2:B5 \n1\n' +
      "set 0 cells, added 0 rows and 0 sheets, deleted 1 sheets\n3\nNone 10\nA,-40\n",
    JSON.stringify(r),
  );
  console.log(`     ${millions(r)}`);
});

await check("icons of the newer sets with steps, a curve and bars of error are written, and a rule goes with all its rows", async () => {
  const r = await exec(
    "cd /work; csv2xlsx --header latest.xlsx --sheet One --chart 'scatter; x=A; y=B; trend; fit=poly2; equation; errors=10%' " +
      "--when B2:B4 icons '3Stars,at=0:50,numbers' --when B2:B4 bar '5B9BD5,solid' chg.csv && " +
      "xlsxedit latest.xlsx latest2.xlsx --when A2:A4 icons '5Boxes,reverse,only' --when B2:B4 icons '3Flags,at=40:80' && " +
      "unzip -p latest2.xlsx xl/worksheets/sheet1.xml | grep -o -E 'x14:iconSet iconSet=\"[^>]*|<cfvo type=\"percent\" val=\"[48]0\"/>' | tr '\n' ' '; echo; " +
      "unzip -p latest2.xlsx xl/charts/chart1.xml | grep -o -E '<c:(trendlineType|order|dispEq|errValType|val) val=\"[a-z0-9]*\"/>' | tr '\n' ' '; echo; " +
      "xlsxedit latest2.xlsx latest3.xlsx --delete-rows 2:4 && unzip -p latest3.xlsx xl/worksheets/sheet1.xml | grep -c -E 'cfRule|sqref'; " +
      "python3 -c 'import zipfile, xml.dom.minidom as m; z = zipfile.ZipFile(\"latest3.xlsx\"); print(z.testzip(), len([m.parseString(z.read(n)) for n in z.namelist()]))'; " +
      "csv2xlsx no.xlsx --chart 'pie; y=B; errors=5' chg.csv; echo $?",
  );
  assert.equal(
    r.stdout,
    "wrote 4 rows in 1 sheets, 1 charts\n" +
      'added 2 conditional formats and 0 charts to the sheet "One"\n' +
      '<cfvo type="percent" val="40"/> <cfvo type="percent" val="80"/> x14:iconSet iconSet="3Stars" x14:iconSet iconSet="5Boxes" showValue="0" reverse="1" \n' +
      '<c:order val="0"/> <c:trendlineType val="poly"/> <c:order val="2"/> <c:dispEq val="1"/> <c:errValType val="percentage"/> <c:val val="10"/> \n' +
      "set 0 cells, added 0 rows and 0 sheets, took out 3 rows at row 2; 2 references were to nothing but those rows and are #REF! now, the first in the chart xl/charts/chart1.xml\n0\nNone 10\n1\n",
    JSON.stringify(r),
  );
  assert.match(r.stderr, /errors= is for column, bar, line and scatter charts/);
  console.log(`     ${millions(r)}`);
});

// What this test made is deleted (specification §5.13).
await fetch(`${base}/${box}`, { method: "DELETE", headers });
console.log(`${passed} checks passed`);
