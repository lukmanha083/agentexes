// Stand-ins for the GitHub and Google APIs.
//
// The sandbox's test deployment sends its tool requests here instead of to the
// internet (the binding FAKE_PROVIDERS), with their addresses unchanged: this
// Worker answers by the host and path a request was meant for, and keeps a
// dump of everything it received.
//
// Tokens: "fake-github-token" for api.github.com, "fake-google-token" for the
// Google hosts. Anything else is answered 401, like an expired token.
//
//   GET api.github.com/__dump    the requests received, oldest first
//   GET api.github.com/__reset   empties the dump

import { DurableObject } from "cloudflare:workers";

// Keeps the dump: Workers have no memory between requests.
export class Dump extends DurableObject {
  constructor(ctx, env) {
    super(ctx, env);
    ctx.storage.sql.exec(
      "CREATE TABLE IF NOT EXISTS requests (id INTEGER PRIMARY KEY AUTOINCREMENT, entry TEXT)",
    );
  }
  add(entry) {
    this.ctx.storage.sql.exec("INSERT INTO requests (entry) VALUES (?)", JSON.stringify(entry));
  }
  all() {
    return [...this.ctx.storage.sql.exec("SELECT entry FROM requests ORDER BY id")].map((r) =>
      JSON.parse(r.entry),
    );
  }
  reset() {
    this.ctx.storage.sql.exec("DELETE FROM requests");
  }
}

const b64url = (text) =>
  btoa(String.fromCharCode(...new TextEncoder().encode(text)))
    .replace(/\+/g, "-")
    .replace(/\//g, "_")
    .replace(/=+$/, "");

const ISSUES = [
  { number: 1, title: "Sandbox prints nothing", state: "open", user: { login: "fake-octocat" } },
  { number: 2, title: "Add a tool for labels", state: "open", user: { login: "fake-hubot" } },
  { number: 3, title: "Old problem", state: "closed", user: { login: "fake-octocat" } },
];

const MESSAGE = {
  id: "m1",
  threadId: "t1",
  labelIds: ["INBOX", "UNREAD"],
  snippet: "The report is attached",
  payload: {
    mimeType: "multipart/mixed",
    headers: [
      { name: "From", value: "Ann Example <ann@example.com>" },
      { name: "To", value: "me@example.com" },
      { name: "Subject", value: "Quarterly report" },
      { name: "Date", value: "Tue, 15 Dec 2026 09:00:00 +0000" },
    ],
    parts: [
      { mimeType: "text/plain", body: { data: b64url("Hello,\nthe report is attached.\nAnn") } },
      { mimeType: "application/pdf", filename: "report.pdf", body: { size: 48213 } },
    ],
  },
};

const SHEET = [
  ["Item", "Price"],
  ["Tea", "3"],
  ["Coffee", "4"],
];

function github(method, path, query) {
  if (method !== "GET") return [404, { message: "Not Found" }];
  if (path === "/user") return [200, { login: "fake-octocat", id: 1, name: "Fake Octocat" }];
  if (/^\/repos\/[^/]+\/[^/]+\/issues$/.test(path)) {
    const state = query.get("state") ?? "open";
    return [200, ISSUES.filter((i) => state === "all" || i.state === state)];
  }
  return [404, { message: "Not Found" }];
}

function gmail(method, path, query, body) {
  const base = "/gmail/v1/users/me";
  if (method === "GET" && path === `${base}/messages`) {
    const hit = (query.get("q") ?? "").includes("nothing") ? [] : [{ id: "m1", threadId: "t1" }];
    return [200, { messages: hit, resultSizeEstimate: hit.length }];
  }
  if (method === "GET" && path === `${base}/messages/m1`) return [200, MESSAGE];
  if (method === "GET" && path === `${base}/labels`) {
    return [200, { labels: [{ id: "INBOX", name: "INBOX" }, { id: "Label_1", name: "Work" }] }];
  }
  if (method === "POST" && path === `${base}/messages/send`) {
    let raw;
    try {
      raw = JSON.parse(body).raw;
    } catch {
      raw = null;
    }
    if (typeof raw !== "string" || !/^[\w-]+$/.test(raw)) {
      return [400, { error: { code: 400, message: "Invalid value for raw" } }];
    }
    return [200, { id: "sent-1", threadId: "t-sent-1", labelIds: ["SENT"] }];
  }
  return [404, { error: { code: 404, message: "Not Found" } }];
}

function drive(method, path, query) {
  if (method !== "GET") return [404, { error: { code: 404, message: "Not Found" } }];
  const file = {
    id: "f1",
    name: "Meeting notes",
    mimeType: "application/vnd.google-apps.document",
    modifiedTime: "2026-12-10T08:00:00Z",
    webViewLink: "https://docs.google.com/document/d/f1/edit",
  };
  if (path === "/drive/v3/files") return [200, { files: [file] }];
  if (path === "/drive/v3/files/f1") return [200, file];
  if (path === "/drive/v3/files/f1/export" && query.get("mimeType") === "text/plain") {
    return [200, "Meeting notes\n\n1. Ship the sandbox.\n"];
  }
  return [404, { error: { code: 404, message: "File not found" } }];
}

function sheets(method, path, query, body) {
  const m = path.match(/^\/v4\/spreadsheets\/s1\/values\/([^/:]+)(:append)?$/);
  if (!m) return [404, { error: { code: 404, message: "Requested entity was not found." } }];
  const range = decodeURIComponent(m[1]);
  if (method === "GET" && !m[2]) return [200, { range, majorDimension: "ROWS", values: SHEET }];
  let values;
  try {
    values = JSON.parse(body).values;
  } catch {
    values = null;
  }
  if (!Array.isArray(values) || query.get("valueInputOption") !== "USER_ENTERED") {
    return [400, { error: { code: 400, message: "Invalid request" } }];
  }
  const cells = values.reduce((n, row) => n + row.length, 0);
  if (method === "POST" && m[2]) {
    return [200, { spreadsheetId: "s1", updates: { updatedRows: values.length, updatedCells: cells } }];
  }
  if (method === "PUT" && !m[2]) {
    return [200, { spreadsheetId: "s1", updatedRange: range, updatedRows: values.length, updatedCells: cells }];
  }
  return [404, { error: { code: 404, message: "Not Found" } }];
}

const HOSTS = {
  "api.github.com": [github, "fake-github-token"],
  "gmail.googleapis.com": [gmail, "fake-google-token"],
  "www.googleapis.com": [drive, "fake-google-token"],
  "sheets.googleapis.com": [sheets, "fake-google-token"],
};

export default {
  async fetch(request, env) {
    const url = new URL(request.url);
    const dump = env.DUMP.get(env.DUMP.idFromName("dump"));
    if (url.hostname === "api.github.com" && url.pathname === "/__dump") {
      return Response.json(await dump.all());
    }
    if (url.hostname === "api.github.com" && url.pathname === "/__reset") {
      await dump.reset();
      return Response.json({ reset: true });
    }
    const body = request.method === "GET" ? "" : await request.text();
    const [handler, token] = HOSTS[url.hostname] ?? [];
    const authorization = request.headers.get("authorization") ?? "";
    let answer;
    if (!handler) answer = [502, { message: `the fake has no host ${url.hostname}` }];
    else if (authorization !== `Bearer ${token}`) answer = [401, { message: "Bad credentials" }];
    else answer = handler(request.method, url.pathname, url.searchParams, body);
    await dump.add({
      method: request.method,
      url: url.toString(),
      authorization,
      body,
      status: answer[0],
    });
    return typeof answer[1] === "string"
      ? new Response(answer[1], { status: answer[0] })
      : Response.json(answer[1], { status: answer[0] });
  },
};
