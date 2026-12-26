// Checks the tools of a test deployment against the stand-ins of worker/fake.
// Run: node worker/fake/check.mjs https://agentexes-sandbox-test.<subdomain>.workers.dev
// The Worker's token is read from worker/.dev.vars.

import assert from "node:assert/strict";
import { readFileSync } from "node:fs";

const base = process.argv[2];
const secret = readFileSync(new URL("../.dev.vars", import.meta.url), "utf8")
  .match(/^SANDBOX_TOKEN=(.*)$/m)[1]
  .trim();
const box = `check-${Date.now()}`;
const GRANTS = { github: { token: "fake-github-token" }, google: { token: "fake-google-token" } };

async function post(action, body) {
  const response = await fetch(`${base}/${box}/${action}`, {
    method: "POST",
    headers: { authorization: `Bearer ${secret}`, "content-type": "application/json" },
    body: JSON.stringify(body),
  });
  return { status: response.status, ...(await response.json()) };
}
const call = (tool, args, grants = GRANTS) => post("call", { tool, args, grants });
const exec = (cmd, more = {}) => post("exec", { cmd, ...more });
const dump = async () => (await call("github_get", { path: "/__dump" })).result.body;

let passed = 0;
async function check(name, work) {
  await work();
  passed += 1;
  console.log(`ok   ${name}`);
}

await call("github_get", { path: "/__reset" });

await check("github_get reads the user and a repository's issues", async () => {
  const user = await call("github_get", { path: "/user" });
  assert.equal(user.result.body.login, "fake-octocat");
  const issues = await call("github_get", { path: "/repos/acme/app/issues", query: { state: "all" } });
  assert.deepEqual(issues.result.body.map((i) => i.number), [1, 2, 3]);
  const missing = await call("github_get", { path: "/nowhere" });
  assert.deepEqual([missing.result.ok, missing.result.status], [false, 404]);
});

await check("the Gmail tools search, read and send", async () => {
  const found = await call("gmail_search", { q: "from:ann" });
  assert.deepEqual(found.result.body.messages, [{ id: "m1", threadId: "t1" }]);
  const message = (await call("gmail_get_message", { id: "m1" })).result.body;
  assert.equal(message.headers.subject, "Quarterly report");
  assert.equal(message.body, "Hello,\nthe report is attached.\nAnn");
  assert.deepEqual(message.attachments, [{ filename: "report.pdf", mimeType: "application/pdf", size: 48213 }]);
  const labels = await call("gmail_list_labels", {});
  assert.equal(labels.result.body.labels.length, 2);
  const sent = await call("gmail_send", { to: "bob@example.com", subject: "Größe ✓", body: "Thanks, Ann." });
  assert.equal(sent.result.body.id, "sent-1");
});

await check("the Drive and Sheets tools read and write", async () => {
  const files = await call("drive_search", { q: "name contains 'notes'" });
  assert.equal(files.result.body.files[0].id, "f1");
  const file = await call("drive_get_file", { file_id: "f1" });
  assert.equal(file.result.body.content, "Meeting notes\n\n1. Ship the sandbox.\n");
  const rows = await call("sheets_read", { spreadsheet_id: "s1", range: "Sheet1!A1:B3" });
  assert.deepEqual(rows.result.body.values[1], ["Tea", "3"]);
  const added = await call("sheets_append", { spreadsheet_id: "s1", range: "Sheet1!A1", values: [["Milk", 2]] });
  assert.equal(added.result.body.updates.updatedCells, 2);
  const put = await call("sheets_update", { spreadsheet_id: "s1", range: "Sheet1!B2", values: [[5]] });
  assert.equal(put.result.body.updatedRange, "Sheet1!B2");
});

await check("what reached the providers is what the tools should send", async () => {
  const seen = await dump();
  const of = (part) => seen.find((r) => r.url.includes(part));
  assert.equal(of("/user").authorization, "Bearer fake-github-token");
  assert.equal(of("/issues").url, "https://api.github.com/repos/acme/app/issues?state=all");
  assert.equal(of("/messages?").url, "https://gmail.googleapis.com/gmail/v1/users/me/messages?q=from%3Aann&maxResults=25");
  assert.equal(of("/export").url, "https://www.googleapis.com/drive/v3/files/f1/export?mimeType=text%2Fplain");
  assert.equal(of(":append").url, "https://sheets.googleapis.com/v4/spreadsheets/s1/values/Sheet1!A1:append?valueInputOption=USER_ENTERED");
  const send = of("/messages/send");
  assert.equal(send.authorization, "Bearer fake-google-token");
  const mail = Buffer.from(JSON.parse(send.body).raw, "base64url").toString();
  assert.match(mail, /^To: bob@example\.com\r\nSubject: =\?UTF-8\?B\?/);
  assert.ok(mail.endsWith(Buffer.from("Thanks, Ann.").toString("base64")));
  // Each provider saw only its own token.
  for (const r of seen) {
    const github = r.url.startsWith("https://api.github.com/");
    assert.equal(r.authorization, `Bearer fake-${github ? "github" : "google"}-token`, r.url);
  }
});

await check("a shell command in the sandbox calls the tools and combines them", async () => {
  const listed = await exec("tool | cut -f1 | tr '\\n' ' '", { grants: GRANTS });
  // The ten granted tools, then those of the browser and the search service
  // if the deployment has them.
  const names = listed.stdout.trim().split(" ");
  assert.equal(names.filter((n) => !/^(browser_|web_search)/.test(n)).length, 10);
  const piped = await exec(
    `tool github_get '{"path":"/repos/acme/app/issues"}' | grep -o '"title":"[^"]*"' | wc -l;` +
      `tool gmail_get_message '{"id":"m1"}' | grep -o '"subject":"[^"]*"';` +
      `tool sheets_read '{"spreadsheet_id":"s1","range":"A1:B3"}' > /work/sheet.json; wc -c < /work/sheet.json`,
    { grants: GRANTS },
  );
  assert.equal(piped.code, 0, piped.stderr);
  const lines = piped.stdout.trim().split("\n");
  assert.equal(lines[0].trim(), "2");
  assert.equal(lines[1], '"subject":"Quarterly report"');
  assert.ok(Number(lines[2]) > 50);
});

await check("the guest never sees a token, and a grant ends with its command", async () => {
  const look = await exec("env; cat /proc/self/environ 2>/dev/null; grep -r fake- /work /root /tmp /etc /proc /usr/local 2>/dev/null | head -3; echo done", { grants: GRANTS });
  assert.ok(look.stdout.endsWith("done\n"));
  assert.ok(!(look.stdout + look.stderr).includes("fake-g"));
  const later = await exec(`tool github_get '{"path":"/user"}'; echo rc=$?`);
  assert.equal(later.stdout, "rc=1\n");
  assert.match(later.stderr, /needs a github grant/);
});

await check("a command changes data only with allowWrites", async () => {
  const send = `tool gmail_send '{"to":"bob@example.com","subject":"From the shell","body":"hi"}'; echo rc=$?`;
  const before = (await dump()).length;
  const refused = await exec(send, { grants: GRANTS });
  assert.equal(refused.stdout, "rc=1\n");
  assert.match(refused.stderr, /changes data and was not allowed/);
  assert.equal((await dump()).length, before); // nothing reached the provider
  const allowed = await exec(send, { grants: GRANTS, allowWrites: true });
  assert.match(allowed.stdout, /"id":"sent-1".*\nrc=0\n$/s);
});

await check("a rejected token, a missing grant and bad arguments are told apart", async () => {
  const expired = await call("github_get", { path: "/user" }, { github: { token: "expired-token" } });
  assert.deepEqual([expired.ok, expired.result.status], [true, 401]);
  const wrong = await call("gmail_list_labels", {}, { google: { token: "fake-github-token" } });
  assert.equal(wrong.result.status, 401);
  const none = await call("gmail_list_labels", {}, { github: GRANTS.github });
  assert.deepEqual([none.status, none.error.code], [403, "not_granted"]);
  const limited = await call("sheets_read", { spreadsheet_id: "s1", range: "A1" }, { google: { token: "fake-google-token", capabilities: ["gmail"] } });
  assert.equal(limited.error.code, "not_granted");
  const bad = await call("gmail_send", { to: "a@example.com\r\nBcc: x@example.com", subject: "s", body: "b" });
  assert.deepEqual([bad.status, bad.error.code], [400, "invalid_arguments"]);
  const grants = await exec("true", { grants: { github: { token: "a b" } } });
  assert.deepEqual([grants.status, grants.error.code], [400, "invalid_grants"]);
});

await check("the record lists the calls without their content", async () => {
  const response = await fetch(`${base}/${box}/calls?limit=1000`, { headers: { authorization: `Bearer ${secret}` } });
  const { calls } = await response.json();
  assert.ok(calls.some((c) => c.tool === "gmail_send" && c.origin === "guest" && c.outcome === "writes_not_allowed"));
  assert.ok(calls.some((c) => c.tool === "gmail_send" && c.origin === "guest" && c.outcome === "200"));
  assert.ok(calls.some((c) => c.tool === "github_get" && c.origin === "api" && c.outcome === "401"));
  assert.ok(!JSON.stringify(calls).includes("fake-"));
  const open = await fetch(`${base}/${box}/calls`);
  assert.equal(open.status, 401);
});

console.log(`${passed} checks passed against ${base}`);
