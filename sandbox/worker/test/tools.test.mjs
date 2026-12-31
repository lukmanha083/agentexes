// Tests of tools.js against providers that are played by this file.
// Run: node --test worker/test/*.test.mjs

import assert from "node:assert/strict";
import { DatabaseSync } from "node:sqlite";
import { test } from "node:test";
import { hostAllowed, mailMessage, readGrants, ToolError, Tools, validate } from "../src/tools.js";

// The tools with a database in memory and a `fetch` the test answers.
// `requests` records what was sent.
function setup(answer = () => [200, {}]) {
  const db = new DatabaseSync(":memory:");
  const world = { requests: [] };
  world.tools = new Tools({
    sql: { exec: (query, ...values) => db.prepare(query).all(...values) },
    now: () => 1_800_000_000_000,
    fetch: async (url, init = {}) => {
      const request = { url: new URL(url), init };
      world.requests.push(request);
      const [status, body] = await answer(request);
      return new Response(typeof body === "string" ? body : JSON.stringify(body), { status });
    },
  });
  world.db = db;
  return world;
}

const GITHUB = readGrants({ github: { token: "gho_SECRET" } });
const GOOGLE = readGrants({ google: { token: "ya29.SECRET" } });

const rejects = (promise, code) =>
  assert.rejects(promise, (e) => e instanceof ToolError && e.code === code);
const refuses = (grants) =>
  assert.throws(() => readGrants(grants), (e) => e.code === "invalid_grants", JSON.stringify(grants));

test("grants are checked before anything is sent", () => {
  assert.deepEqual(readGrants(undefined), {});
  assert.deepEqual(readGrants({ google: { token: "t", capabilities: ["gmail"] } }), {
    google: { token: "t", capabilities: ["gmail"] },
  });
  assert.deepEqual(GOOGLE.google.capabilities, ["gmail", "drive", "sheets"]);
  refuses("token");
  refuses([]);
  refuses({ gitlab: { token: "t" } });
  refuses({ github: "t" });
  refuses({ github: { token: "" } });
  // A token with a line break would add a header to the request.
  refuses({ github: { token: "t\r\nx-other: 1" } });
  refuses({ github: { token: "two words" } });
  refuses({ google: { token: "t", capabilities: ["mail"] } });
  refuses({ google: { token: "t", capabilities: "gmail" } });
});

test("a call carries the grant's token to the provider's host only", async () => {
  const world = setup(() => [200, { login: "octocat" }]);
  const call = (args) => world.tools.call("github_get", args, { grants: GITHUB, origin: "guest" });

  const result = await call({ path: "/repos/a/b/issues", query: { state: "open", per_page: 5 } });
  assert.deepEqual(result, { ok: true, status: 200, body: { login: "octocat" } });
  const sent = world.requests.at(-1);
  assert.equal(sent.url.href, "https://api.github.com/repos/a/b/issues?state=open&per_page=5");
  assert.equal(sent.init.headers.authorization, "Bearer gho_SECRET");
  assert.equal(sent.init.redirect, "manual");

  // Whatever the path says, the request stays on api.github.com.
  for (const path of ["//evil.example/x", "/\\evil.example/x", "/@evil.example/x", "/../../x"]) {
    await call({ path });
    assert.equal(world.requests.at(-1).url.origin, "https://api.github.com", path);
  }
  for (const path of ["https://evil.example/x", "@evil.example/x", ".evil.example/x", ""]) {
    const before = world.requests.length;
    await rejects(call({ path }), "invalid_arguments");
    assert.equal(world.requests.length, before, path);
  }
});

test("the token is neither returned nor stored", async () => {
  const world = setup(() => [200, { login: "octocat" }]);
  const result = await world.tools.call("github_get", { path: "/user" }, { grants: GITHUB, origin: "api" });
  const seen = JSON.stringify([result, world.tools.list(GITHUB), world.tools.calls()]);
  assert.ok(!seen.includes("gho_SECRET"));
  for (const { name } of world.db.prepare("SELECT name FROM sqlite_master WHERE type = 'table'").all()) {
    assert.ok(!JSON.stringify(world.db.prepare(`SELECT * FROM "${name}"`).all()).includes("gho_SECRET"));
  }
});

test("a tool needs a grant for its provider and capability", async () => {
  const world = setup();
  const gmailOnly = readGrants({ google: { token: "t", capabilities: ["gmail"] } });
  const names = (grants) => world.tools.list(grants).map((t) => t.name);

  assert.deepEqual(names({}), []);
  assert.deepEqual(names(GITHUB), ["github_get"]);
  assert.ok(names(gmailOnly).includes("gmail_search") && !names(gmailOnly).includes("sheets_read"));
  assert.equal(names(undefined).length, 10);
  // Without a browser in the deployment its tools do not exist.
  await rejects(world.tools.call("browser_fetch", { url: "https://example.com/" }, { grants: {}, origin: "api" }), "not_available");

  const sheet = { spreadsheet_id: "x", range: "A1" };
  await rejects(world.tools.call("sheets_read", sheet, { grants: gmailOnly, origin: "api" }), "not_granted");
  await rejects(world.tools.call("sheets_read", sheet, { grants: GITHUB, origin: "api" }), "not_granted");
  await rejects(world.tools.call("github_get", { path: "/user" }, { grants: {}, origin: "api" }), "not_granted");
  await rejects(world.tools.call("nothing", {}, { grants: GITHUB, origin: "api" }), "unknown_tool");
  assert.equal(world.requests.length, 0);
});

test("a tool that changes data needs permission, and arguments are checked", async () => {
  const world = setup(() => [200, { id: "m1" }]);
  const mail = { to: "a@example.com", subject: "Hi", body: "Hello" };
  const send = (args, allowWrites) =>
    world.tools.call("gmail_send", args, { grants: GOOGLE, origin: "guest", allowWrites });

  await rejects(send(mail, false), "writes_not_allowed");
  await rejects(send({ ...mail, body: undefined }, true), "invalid_arguments");
  await rejects(send({ ...mail, extra: 1 }, true), "invalid_arguments");
  await rejects(send({ ...mail, to: "a@example.com\r\nBcc: thief@example.com" }, true), "invalid_arguments");
  await rejects(send({ ...mail, subject: "x\nBcc: thief@example.com" }, true), "invalid_arguments");
  assert.equal(world.requests.length, 0);

  assert.deepEqual(await send(mail, true), { ok: true, status: 200, body: { id: "m1" } });
  const sent = world.requests.at(-1);
  assert.equal(sent.url.href, "https://gmail.googleapis.com/gmail/v1/users/me/messages/send");
  assert.equal(sent.init.headers.authorization, "Bearer ya29.SECRET");
  const message = Buffer.from(JSON.parse(sent.init.body).raw, "base64url").toString();
  assert.match(message, /^To: a@example\.com\r\nSubject: Hi\r\n/);
  assert.ok(message.endsWith(`\r\n\r\n${Buffer.from("Hello").toString("base64")}`));

  assert.deepEqual(
    world.tools.calls(2).map((c) => [c.tool, c.kind, c.origin, c.outcome]),
    [
      ["gmail_send", "write", "guest", "200"],
      ["gmail_send", "write", "guest", "invalid_arguments"],
    ],
  );
  assert.equal(world.tools.calls().at(-1).outcome, "writes_not_allowed");
});

test("a token the provider rejects shows as the provider's answer", async () => {
  const world = setup(() => [401, { message: "Bad credentials" }]);
  const result = await world.tools.call("github_get", { path: "/user" }, { grants: GITHUB, origin: "api" });
  assert.deepEqual(result, { ok: false, status: 401, body: { message: "Bad credentials" } });
  assert.equal(world.tools.calls()[0].outcome, "401");

  const down = setup(() => {
    throw new Error("network");
  });
  await rejects(
    down.tools.call("github_get", { path: "/user" }, { grants: GITHUB, origin: "api" }),
    "provider_unreachable",
  );
});

test("a message and a document come back as text", async () => {
  const b64 = (s) => Buffer.from(s).toString("base64url");
  const world = setup((r) => {
    if (r.url.pathname.endsWith("/messages/m1")) {
      return [
        200,
        {
          id: "m1",
          snippet: "Hello",
          payload: {
            headers: [
              { name: "From", value: "Ann <ann@example.com>" },
              { name: "Subject", value: "Report" },
              { name: "X-Other", value: "dropped" },
            ],
            parts: [
              { mimeType: "text/html", body: { data: b64("<p>Hello</p>") } },
              { mimeType: "text/plain", body: { data: b64("Hello, wörld") } },
              { mimeType: "application/pdf", filename: "r.pdf", body: { size: 12 } },
            ],
          },
        },
      ];
    }
    if (r.url.pathname.endsWith("/export")) return [200, "The document's text"];
    return [200, { id: "f1", name: "Notes", mimeType: "application/vnd.google-apps.document" }];
  });
  const call = (name, args) => world.tools.call(name, args, { grants: GOOGLE, origin: "api" });

  const message = await call("gmail_get_message", { id: "m1" });
  assert.deepEqual(message.body.headers, { from: "Ann <ann@example.com>", subject: "Report" });
  assert.equal(message.body.body, "Hello, wörld");
  assert.deepEqual(message.body.attachments, [{ filename: "r.pdf", mimeType: "application/pdf", size: 12 }]);

  const file = await call("drive_get_file", { file_id: "f 1/x" });
  assert.equal(file.body.content, "The document's text");
  const exported = world.requests.at(-1).url;
  assert.equal(exported.pathname, "/drive/v3/files/f%201%2Fx/export");
  assert.equal(exported.searchParams.get("mimeType"), "text/plain");
});

test("mail headers outside ASCII are encoded, and schemas are enforced", () => {
  const raw = mailMessage({ to: "a@example.com", subject: "Größe ✓", body: "x" });
  const message = Buffer.from(raw, "base64url").toString();
  const word = message.match(/Subject: =\?UTF-8\?B\?([^?]+)\?=/)[1];
  assert.equal(Buffer.from(word, "base64").toString(), "Größe ✓");

  const schema = { type: "object", properties: { n: { type: "integer", minimum: 1, maximum: 9 } }, required: ["n"] };
  validate(schema, { n: 3 });
  for (const bad of [{}, { n: 0 }, { n: 10 }, { n: "3" }, { n: 1.5 }, [], null, { n: 1, m: 2 }]) {
    assert.throws(() => validate(schema, bad), ToolError, JSON.stringify(bad));
  }
});

// The tools with a browser played by the test. A page is opened in a session,
// which `sent` records: it lands on `lands` (or where it was sent), or does
// not open at all. `page(action, params)` answers as the browser service
// would for a quick action, of which `asked` records what it was asked.
const HTML = "<html><body><h1>Example</h1></body></html>";
// `loads` is how long the page takes to load, and `requests` when each of
// its requests is answered, in milliseconds after it was opened.
function withBrowser(
  page,
  { hosts = ["example.com", "*.wiki.example"], budgetMs = 10_000, lands, leaves, opens = true, picture = PNG, loads = 0, requests = [] } = {},
) {
  const db = new DatabaseSync(":memory:");
  const world = { asked: [], sent: [], usedMs: 0, time: 1_800_000_000_000, closed: 0, url: null, opened: null };
  const value = (v) => ({ result: { value: v } });
  const heard = new Map();
  const tell = (method, params) => (heard.get(method) ?? []).forEach((f) => f(params));
  let answered = 0;
  const send = async (method, params) => {
    world.sent.push({ method, params });
    if (method === "Page.navigate") {
      world.url = lands ?? params.url;
      world.opened = world.time;
      answered = 0;
      requests.forEach((_, i) => tell("Network.requestWillBeSent", { requestId: `r${i}` }));
      return opens ? {} : { errorText: "net::ERR_BLOCKED_BY_CLIENT" };
    }
    if (method === "Page.getLayoutMetrics") return { cssContentSize: { width: 800, height: 30_000 } };
    if (method === "Page.captureScreenshot") return (world.url = leaves ?? world.url), { data: Buffer.from(picture).toString("base64") };
    if (method !== "Runtime.evaluate") return {};
    const script = params.expression;
    if (script === "document.readyState") return value(world.time - world.opened >= loads ? "complete" : "loading");
    if (script.includes("location.href")) return value({ url: world.url, title: "Example", text: "Example" });
    // `leaves`: the page goes there while its content is taken.
    if (script.includes("outerHTML")) return (world.url = leaves ?? world.url), value(HTML);
    return assert.fail(`not a script of the tools: ${script}`);
  };
  world.tools = new Tools({
    sql: { exec: (query, ...values) => db.prepare(query).all(...values) },
    now: () => world.time,
    fetch: () => assert.fail("the browser tools do not use fetch"),
    browser: {
      hosts,
      budgetMs,
      meter: { used: async () => world.usedMs, add: async (ms) => void (world.usedMs += ms) },
      sleep: async (ms) => {
        world.time += ms;
        const order = requests.map((at, i) => [at, i]).sort((a, b) => a[0] - b[0]);
        for (; answered < order.length && order[answered][0] <= world.time - world.opened; answered++) {
          tell("Network.loadingFinished", { requestId: `r${order[answered][1]}` });
        }
      },
      session: async () => {
        if (!page) throw new Error("no browser");
        return {
          send,
          on: (method, f) => void heard.set(method, [...(heard.get(method) ?? []), f]),
          close: async () => void (world.closed += 1),
        };
      },
      quickAction: async (action, params) => {
        world.asked.push({ action, params });
        return page(action, params);
      },
    },
  });
  world.call = (name, args) => world.tools.call(name, args, { grants: {}, origin: "guest" });
  return world;
}

const PNG = new Uint8Array([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 1, 2, 3]);
const timed = (body, ms, init = {}) =>
  new Response(body, { ...init, headers: { "x-browser-ms-used": String(ms), ...init.headers } });
// The time a session of these tests takes: it waits once for the page.
const OPENED = 300;

test("the browser returns a page as text and as a picture, without any grant", async () => {
  const world = withBrowser(() => timed(JSON.stringify({ success: true, result: "# Example\n\nHello" }), 1200));
  assert.deepEqual(world.tools.list({}).map((t) => t.name), ["browser_fetch", "browser_screenshot", "browser_act"]);

  const page = await world.call("browser_fetch", { url: "https://example.com/a?b=1" });
  assert.deepEqual(page.body, { url: "https://example.com/a?b=1", markdown: "# Example\n\nHello", truncated: false, browserMs: OPENED + 1200 });
  assert.equal(page.plain, "# Example\n\nHello\n");
  assert.equal(world.sent.find((c) => c.method === "Page.navigate").params.url, "https://example.com/a?b=1");
  // The service is given the page's text, not its address, and may ask nothing.
  assert.deepEqual(world.asked, [
    { action: "markdown", params: { html: HTML, setJavaScriptEnabled: false, rejectRequestPattern: ["^https?:"] } },
  ]);
  assert.equal(world.closed, 1);

  world.sent.length = 0;
  const shot = await world.call("browser_screenshot", { url: "https://sub.wiki.example/", full_page: true, width: 800 });
  assert.deepEqual(shot.binary, PNG);
  assert.deepEqual(shot.body, { url: "https://sub.wiki.example/", bytes: PNG.length, browserMs: OPENED + 200 });
  // The window is made as high as the whole page, to a height that is bounded.
  const sized = world.sent.filter((c) => c.method === "Emulation.setDeviceMetricsOverride").map((c) => c.params);
  assert.deepEqual(sized, [
    { width: 800, height: 800, deviceScaleFactor: 1, mobile: false },
    { width: 800, height: 4_096, deviceScaleFactor: 1, mobile: false },
  ]);
  assert.equal(world.asked.length, 1);
  assert.equal(world.closed, 2);
  world.sent.length = 0;
  await world.call("browser_screenshot", { url: "https://example.com/" });
  assert.equal(world.sent.filter((c) => c.method === "Emulation.setDeviceMetricsOverride").length, 1);

  // Plain text, as the service may also answer, is taken as the page.
  const plain = withBrowser(() => timed("Just text", 100));
  assert.equal((await plain.call("browser_fetch", { url: "https://example.com/" })).body.markdown, "Just text");
});

test("the browser opens only the hosts on the list", async () => {
  const world = withBrowser(() => timed("x", 1));
  for (const url of [
    "https://evil.example/",
    "https://example.com.evil.example/",
    "https://notexample.com/",
    "https://wiki.example/", // *.wiki.example covers the hosts under it, not itself
    "https://user:pw@example.com/",
    "https://example.com@evil.example/",
  ]) {
    await assert.rejects(world.call("browser_fetch", { url }), (e) => ["host_not_allowed", "invalid_arguments"].includes(e.code), url);
  }
  for (const url of ["file:///etc/passwd", "javascript:alert(1)", "not a url", "ftp://example.com/"]) {
    await rejects(world.call("browser_screenshot", { url }), "invalid_arguments");
  }
  assert.deepEqual([world.asked.length, world.sent.length], [0, 0]);
  assert.ok(hostAllowed(["*"], "anything.example") && !hostAllowed([], "example.com"));

  // A page that sent the browser to another host is not handed over, as
  // text or as a picture, and nothing is asked of the service about it.
  const moved = withBrowser(() => timed("secret", 5), { lands: "https://evil.example/x" });
  await rejects(moved.call("browser_fetch", { url: "https://example.com/" }), "host_not_allowed");
  await rejects(moved.call("browser_screenshot", { url: "https://example.com/" }), "host_not_allowed");
  assert.equal(moved.asked.length, 0);
  assert.deepEqual([moved.closed, moved.usedMs], [2, 2 * OPENED]);
  // Nor one that went there while it was read: the address is asked before
  // the content is taken and after.
  const during = withBrowser(() => timed("secret", 5), { leaves: "https://evil.example/later" });
  await rejects(during.call("browser_fetch", { url: "https://example.com/" }), "host_not_allowed");
  await rejects(during.call("browser_screenshot", { url: "https://example.com/" }), "host_not_allowed");
  assert.equal(during.asked.length, 0);
  // One that stayed on the list is, under the address it came to.
  const on = withBrowser(() => timed("moved", 5), { lands: "https://sub.wiki.example/there" });
  assert.equal((await on.call("browser_fetch", { url: "https://example.com/" })).body.url, "https://sub.wiki.example/there");

  // No hosts: no browser tools.
  const off = withBrowser(() => assert.fail("not asked"), { hosts: [] });
  assert.deepEqual(off.tools.list({}), []);
  await rejects(off.call("browser_fetch", { url: "https://example.com/" }), "not_available");
});

test("browser time is counted, and the tools stop at the budget", async () => {
  const world = withBrowser(() => timed("x", 4000), { budgetMs: 10_000 });
  const fetchPage = () => world.call("browser_fetch", { url: "https://example.com/" });
  await fetchPage();
  await fetchPage();
  // The session's time and the service's own figure for the text.
  assert.equal(world.usedMs, 2 * (OPENED + 4000));
  await fetchPage(); // 8.6 s of 10 s used: still allowed, and goes over
  assert.equal(world.usedMs, 3 * (OPENED + 4000));
  await rejects(fetchPage(), "browser_budget_spent");
  await rejects(world.call("browser_screenshot", { url: "https://example.com/" }), "browser_budget_spent");
  assert.equal(world.asked.length, 3);
  assert.equal(world.tools.calls()[0].outcome, "browser_budget_spent");

  // Without the service's own figure, the time waited is counted (here: none).
  const untimed = withBrowser(() => new Response("x"));
  await untimed.call("browser_fetch", { url: "https://example.com/" });
  assert.equal(untimed.usedMs, OPENED);
  // A page that waits for its loading takes the longer.
  await untimed.call("browser_fetch", { url: "https://example.com/", wait: "network" });
  assert.equal(untimed.usedMs, 2 * OPENED + 500);
});

test("the browser's failures come back as results", async () => {
  const failing = withBrowser(() =>
    timed(JSON.stringify({ success: false, errors: [{ code: 2001, message: "Rate limit exceeded" }] }), 0, { status: 429 }),
  );
  const limited = await failing.call("browser_fetch", { url: "https://example.com/" });
  assert.deepEqual([limited.ok, limited.status, limited.body.errors[0].code], [false, 429, 2001]);

  // Something that is not a picture is not passed on as one.
  const notPng = withBrowser(() => assert.fail("not asked"), { picture: new TextEncoder().encode("<html>error</html>") });
  const shot = await notPng.call("browser_screenshot", { url: "https://example.com/" });
  assert.deepEqual([shot.ok, shot.status, shot.binary], [false, 502, undefined]);

  // A page that does not open, as one the session may not reach.
  const shut = withBrowser(() => assert.fail("not asked"), { opens: false });
  for (const tool of ["browser_fetch", "browser_screenshot"]) {
    const none = await shut.call(tool, { url: "https://example.com/" });
    assert.deepEqual([none.ok, none.status, none.body.failed.step], [false, 502, 0]);
  }
  assert.equal(shut.closed, 2);

  const down = withBrowser(null);
  await rejects(down.call("browser_fetch", { url: "https://example.com/" }), "provider_unreachable");
  await rejects(failing.call("browser_screenshot", { url: "https://example.com/", width: 99999 }), "invalid_arguments");
});

// A browser session played by the test: a page with a search form. `sent`
// records the protocol commands; scripts run in the page are answered by
// what they contain.
function withSession({ hosts = ["shop.example"], lands = "https://shop.example/results?q=tea" } = {}) {
  const db = new DatabaseSync(":memory:");
  const world = { sent: [], usedMs: 0, time: 1_800_000_000_000, closed: 0, filled: null, url: null };
  const send = async (method, params) => {
    world.sent.push({ method, params });
    if (method === "Page.navigate") world.url = params.url;
    if (method === "Input.dispatchKeyEvent" && params.type === "keyDown" && params.key === "Enter") world.url = lands;
    if (method === "Page.captureScreenshot") return { data: Buffer.from(PNG).toString("base64") };
    if (method !== "Runtime.evaluate") return {};
    const script = params.expression;
    const value = (v) => ({ result: { value: v } });
    if (script === "document.readyState") return value("complete");
    if (script.includes("location.href")) return value({ url: world.url, title: "Shop", text: `Results for ${world.filled}` });
    const missing = script.includes("#missing");
    if (script.includes("dispatchEvent")) {
      if (!missing) world.filled = script.match(/const value = (".*?");/)[1];
      return value(!missing);
    }
    if (script.includes("getBoundingClientRect")) return value(missing ? null : { x: 100, y: 50 });
    return value(!missing); // wait_for
  };
  world.tools = new Tools({
    sql: { exec: (query, ...values) => db.prepare(query).all(...values) },
    now: () => (world.time += 50),
    fetch: () => assert.fail("not used"),
    browser: {
      hosts,
      budgetMs: 3_600_000,
      meter: { used: async () => world.usedMs, add: async (ms) => void (world.usedMs += ms) },
      quickAction: () => assert.fail("not used"),
      sleep: async (ms) => void (world.time += ms),
      session: async () => ({ send, close: async () => void (world.closed += 1) }),
    },
  });
  world.act = (args, allowWrites = true) =>
    world.tools.call("browser_act", args, { grants: {}, origin: "guest", allowWrites });
  return world;
}

const SEARCH_STEPS = [
  { action: "fill", selector: "input[name=q]", value: 'tea "green"' },
  { action: "press", key: "Enter" },
  { action: "wait_for", selector: ".result" },
];

test("browser_act fills a form, submits it and returns the page it ends on", async () => {
  const world = withSession();
  const done = await world.act({ url: "https://shop.example/", steps: SEARCH_STEPS });
  assert.equal(done.ok, true);
  assert.equal(done.body.url, "https://shop.example/results?q=tea");
  // The value reached the page as data: its quotes did not end the script.
  assert.equal(JSON.parse(world.filled), 'tea "green"');
  assert.equal(done.plain, `Results for ${world.filled}\n`);
  assert.equal(world.closed, 1);
  assert.ok(world.usedMs > 0);
  assert.ok(world.sent.some((c) => c.method === "Input.dispatchKeyEvent" && c.params.text === "\r"));

  const clicked = await world.act({ url: "https://shop.example/", steps: [{ action: "click", selector: "button" }], output: "screenshot" });
  assert.deepEqual(clicked.binary, PNG);
  const mouse = world.sent.filter((c) => c.method === "Input.dispatchMouseEvent").map((c) => c.params.type);
  assert.deepEqual(mouse, ["mouseMoved", "mousePressed", "mouseReleased"]);
});

test("browser_act stops at a step that cannot be done, and always closes the browser", async () => {
  const world = withSession();
  const failed = await world.act({
    url: "https://shop.example/",
    steps: [{ action: "click", selector: "#missing" }, { action: "press", key: "Enter" }],
  });
  assert.deepEqual([failed.ok, failed.status], [false, 422]);
  assert.deepEqual(failed.body.failed, { step: 1, action: "click", error: "nothing matches #missing" });
  assert.ok(!world.sent.some((c) => c.method === "Input.dispatchKeyEvent"));
  assert.equal(world.closed, 1);

  const never = await world.act({ url: "https://shop.example/", steps: [{ action: "wait_for", selector: "#missing" }] });
  assert.equal(never.body.failed.error, "#missing did not appear");
  assert.equal(world.closed, 2);
});

test("browser_act needs permission, an allowed host and well-formed steps", async () => {
  const world = withSession();
  const steps = SEARCH_STEPS;
  await rejects(world.act({ url: "https://shop.example/", steps }, false), "writes_not_allowed");
  await rejects(world.act({ url: "https://evil.example/", steps }), "host_not_allowed");
  await rejects(world.act({ url: "https://shop.example/", steps: [{ action: "fill", value: "x" }] }), "invalid_arguments");
  await rejects(world.act({ url: "https://shop.example/", steps: [{ action: "press", key: "F5" }] }), "invalid_arguments");
  await rejects(world.act({ url: "https://shop.example/", steps: [{ action: "run", selector: "a" }] }), "invalid_arguments");
  await rejects(world.act({ url: "https://shop.example/", steps: Array(21).fill({ action: "wait" }) }), "invalid_arguments");
  assert.equal(world.sent.length, 0);

  // Steps that end on a host off the list give nothing back.
  const led = withSession({ lands: "https://evil.example/thanks" });
  await rejects(led.act({ url: "https://shop.example/", steps }), "host_not_allowed");
  assert.equal(led.closed, 1);
});

test("web_search asks the deployment's search service, within its budget", async () => {
  const db = new DatabaseSync(":memory:");
  const world = { asked: [], used: 0, answer: null };
  const make = (budget) =>
    new Tools({
      sql: { exec: (query, ...values) => db.prepare(query).all(...values) },
      now: () => 1_800_000_000_000,
      fetch: () => assert.fail("not used"),
      search: {
        budget,
        meter: {
          used: async () => world.used,
          add: async (n) => void (world.used += n),
          // As the deployment's meter: the look and the count are one step.
          take: async (most) => (world.used < most ? ((world.used += 1), "2027-01") : null),
          give: async (month) => void (assert.equal(month, "2027-01"), (world.used -= 1)),
        },
        websearch: async (query, limit) => {
          world.asked.push({ query, limit });
          if (world.down) throw new Error("no route");
          return (
            world.answer ??
            Response.json({
              items: [{ title: "Tea", url: "https://tea.example/", description: "About tea", extra: 1 }],
              metadata: { query },
            })
          );
        },
      },
    });
  const tools = make(2);
  const call = (args) => tools.call("web_search", args, { grants: {}, origin: "guest" });

  assert.deepEqual(tools.list({}).map((t) => t.name), ["web_search"]);
  const found = await call({ q: "green tea", count: 3 });
  assert.deepEqual(found.body, {
    query: "green tea",
    results: [{ title: "Tea", url: "https://tea.example/", description: "About tea" }],
  });
  assert.deepEqual(world.asked[0], { query: "green tea", limit: 3 });

  // A refusal is a result, and is counted like any answered request.
  world.answer = Response.json({ success: false, error: { message: "no credits" } }, { status: 402 });
  const refused = await call({ q: "second" });
  assert.deepEqual([refused.ok, refused.status, refused.body.error], [false, 402, "no credits"]);
  await rejects(call({ q: "third" }), "search_budget_spent");
  assert.equal(world.asked.length, 2);
  await rejects(call({ q: "x", count: 11 }), "invalid_arguments");

  // A search the service did not answer is not counted; one it answered
  // with what cannot be read is.
  world.used = 0;
  world.down = true;
  await rejects(call({ q: "down" }), "provider_unreachable");
  assert.equal(world.used, 0);
  world.down = false;
  world.answer = new Response("<html>gateway error</html>", { status: 502 });
  await rejects(call({ q: "unreadable" }), "provider_unreachable");
  assert.equal(world.used, 1);
  // Two at once with one left: one of them is made.
  world.answer = null;
  const asked = world.asked.length;
  const both = await Promise.allSettled([call({ q: "a" }), call({ q: "b" })]);
  assert.deepEqual(both.map((r) => r.status).sort(), ["fulfilled", "rejected"]);
  assert.equal(both.find((r) => r.status === "rejected").reason.code, "search_budget_spent");
  assert.deepEqual([world.used, world.asked.length - asked], [2, 1]);

  // With a budget of nothing the tool does not exist.
  const none = make(0);
  assert.deepEqual(none.list({}), []);
  await rejects(none.call("web_search", { q: "x" }, { grants: {}, origin: "api" }), "not_available");
});

// An answer without an end, in pieces of 64 KiB; `pulled` counts them.
function endless(first = []) {
  const state = { pulled: 0, cancelled: false };
  state.body = new ReadableStream(
    {
      pull(controller) {
        state.pulled += 1;
        const piece = new Uint8Array(64 * 1024).fill(0x78);
        if (state.pulled === 1) piece.set(first);
        controller.enqueue(piece);
      },
      cancel() {
        state.cancelled = true;
      },
    },
    { highWaterMark: 0 },
  );
  return state;
}

test("an answer is read to its limit and no further", async () => {
  // A file of Drive larger than any memory: 256 KiB of it come back.
  const file = endless();
  const db = new DatabaseSync(":memory:");
  const tools = new Tools({
    sql: { exec: (query, ...values) => db.prepare(query).all(...values) },
    now: () => 1_800_000_000_000,
    fetch: async (url) =>
      new URL(url).searchParams.get("alt") === "media"
        ? new Response(file.body)
        : Response.json({ id: "f1", name: "big.txt", mimeType: "text/plain" }),
  });
  const got = await tools.call("drive_get_file", { file_id: "f1" }, { grants: GOOGLE, origin: "guest" });
  assert.equal(got.ok, true);
  assert.ok(file.cancelled);
  assert.ok(file.pulled <= 6, `${file.pulled} pieces were read`);

  // A page as text over the limit is refused when the limit is reached, and
  // its time is counted all the same.
  const page = endless();
  const reading = withBrowser(() => timed(page.body, 300));
  await rejects(reading.call("browser_fetch", { url: "https://example.com/" }), "result_too_large");
  assert.ok(page.cancelled);
  assert.ok(page.pulled <= 66, `${page.pulled} pieces were read`);
  assert.equal(reading.usedMs, OPENED + 300);
});

test("browser_act says so when the page does not open", async () => {
  const world = withSession();
  const send = world.tools.browser.session;
  world.tools.browser.session = async () => {
    const cdp = await send();
    return { ...cdp, send: async (method, params) => (method === "Page.navigate" ? { errorText: "net::ERR_NAME_NOT_RESOLVED" } : cdp.send(method, params)) };
  };
  const failed = await world.act({ url: "https://shop.example/", steps: SEARCH_STEPS });
  assert.deepEqual([failed.ok, failed.status], [false, 422]);
  assert.deepEqual(failed.body.failed, { step: 0, error: "the page did not open: net::ERR_NAME_NOT_RESOLVED" });
  assert.equal(failed.body.url, "https://shop.example/");
  assert.equal(world.closed, 1);
});

test("a page that is read is given its time to load, and to end its requests", async () => {
  // A script that ends after 12 s is waited for; a page that has not loaded
  // in 30 s is no result.
  const slow = withBrowser(() => timed("late", 0), { loads: 12_000, budgetMs: 1e9 });
  const read = await slow.call("browser_fetch", { url: "https://example.com/" });
  assert.deepEqual([read.ok, read.body.markdown], [true, "late"]);
  assert.ok(slow.usedMs >= 12_000 && slow.usedMs < 13_000, String(slow.usedMs));
  const never = withBrowser(() => assert.fail("not asked"), { loads: 40_000, budgetMs: 1e9 });
  for (const tool of ["browser_fetch", "browser_screenshot"]) {
    const none = await never.call(tool, { url: "https://example.com/" });
    assert.deepEqual([none.ok, none.status, none.body.failed], [false, 502, { step: 0, error: "the page did not finish loading in 30 s" }]);
  }
  assert.equal(never.closed, 2);

  // With "network", requests that are under way after the page has loaded
  // are waited for: three for 2 s, of which the page may keep two.
  const busy = () => withBrowser(() => timed("data", 0), { requests: [2000, 2000, 9000, 9000], budgetMs: 1e9 });
  const plain = busy();
  await plain.call("browser_fetch", { url: "https://example.com/" });
  assert.equal(plain.usedMs, OPENED);
  assert.ok(!plain.sent.some((c) => c.method === "Network.enable"));
  const waited = busy();
  await waited.call("browser_fetch", { url: "https://example.com/", wait: "network" });
  assert.ok(waited.usedMs >= 2500 && waited.usedMs < 3000, String(waited.usedMs));
  // One that never ends them is read after the time a page is given for it.
  const hung = withBrowser(() => timed("some", 0), { requests: [1e9, 1e9, 1e9], budgetMs: 1e9 });
  assert.equal((await hung.call("browser_screenshot", { url: "https://example.com/", wait: "network" })).ok, true);
  assert.ok(hung.usedMs >= 10_000 && hung.usedMs < 11_000, String(hung.usedMs));
});
