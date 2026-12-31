// Tools: functions on other systems that an agent can call.
//
// The sandbox does not obtain or keep access to those systems. The platform
// that owns the sandbox holds the OAuth 2.0 grants; with a request it hands
// over the access tokens that request may use (`grants`). A tool call names a
// tool and its arguments; this module checks the arguments, adds the token and
// sends the request to the provider's own host. The guest programs never
// receive a token, and none is stored.
//
// The browser tools are different: the browser is a service of the deployment
// itself (Cloudflare Browser Run), so they need no grant. They are limited by a
// list of hosts and by a budget of browser time for the month.
//
// `web_search` is the same kind of tool: it uses the deployment's own search
// service (Cloudflare Web Search), within a number of searches a month.
//
// The module does no I/O of its own: the database, `fetch` and the browser are
// handed to `Tools`, so it runs unchanged under a test.

const encoder = new TextEncoder();
const decoder = new TextDecoder();

// Bytes of a provider's answer that are read.
const BODY_LIMIT = 256 * 1024;
// Characters of a document or a message that are returned.
const TEXT_LIMIT = 50_000;
// Tool calls kept in the record.
const RECORD_ROWS = 1000;
// Bytes of a screenshot that are returned.
const IMAGE_LIMIT = 5 * 1024 * 1024;
// Bytes of a page as Markdown that are read from the browser service; what
// is returned of them is `TEXT_LIMIT` characters.
const PAGE_LIMIT = 4 * 1024 * 1024;
// Pixels of height of a picture of a whole page.
const FULL_PAGE_PX = 4_096;
// Steps of one browser_act call, and the time they may take together.
const STEP_LIMIT = 20;
const ACT_MS = 60_000;
// How long a page may take to finish loading after a step.
const SETTLE_MS = 10_000;
// And how long a page that is read may take to load at all.
const LOAD_MS = 30_000;

/// An error with a code the caller can act on.
export class ToolError extends Error {
  constructor(code, message) {
    super(message);
    this.code = code;
  }
}

// A provider's tools are grouped into capabilities; a grant may be limited to
// some of them. `scopes` says what the token must have been granted.
export const PROVIDERS = {
  github: { capabilities: { api: ["repo", "read:org"] } },
  google: {
    capabilities: {
      gmail: [
        "https://www.googleapis.com/auth/gmail.readonly",
        "https://www.googleapis.com/auth/gmail.send",
      ],
      drive: ["https://www.googleapis.com/auth/drive.readonly"],
      sheets: ["https://www.googleapis.com/auth/spreadsheets"],
    },
  },
};

const GITHUB_API = "https://api.github.com";
const GMAIL_API = "https://gmail.googleapis.com";
const DRIVE_API = "https://www.googleapis.com";
const SHEETS_API = "https://sheets.googleapis.com";

// --- Bytes and text ---------------------------------------------------------

function base64(bytes) {
  let s = "";
  for (let i = 0; i < bytes.length; i += 0x8000) {
    s += String.fromCharCode(...bytes.subarray(i, i + 0x8000));
  }
  return btoa(s);
}

function base64url(bytes) {
  return base64(bytes).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
}

function fromBase64(text) {
  const s = atob(text.replace(/-/g, "+").replace(/_/g, "/"));
  const out = new Uint8Array(s.length);
  for (let i = 0; i < s.length; i++) out[i] = s.charCodeAt(i);
  return out;
}

function clip(text) {
  return text.length > TEXT_LIMIT
    ? { text: text.slice(0, TEXT_LIMIT), truncated: true }
    : { text, truncated: false };
}

// --- Argument checking ------------------------------------------------------

// Checks a value against the subset of JSON Schema the tools use.
export function validate(schema, value, at = "args") {
  const fail = (what) => {
    throw new ToolError("invalid_arguments", `${at} ${what}`);
  };
  switch (schema.type) {
    case "object": {
      if (value === null || typeof value !== "object" || Array.isArray(value)) {
        fail("must be an object");
      }
      const properties = schema.properties ?? {};
      for (const name of schema.required ?? []) {
        if (value[name] === undefined) fail(`needs "${name}"`);
      }
      for (const [name, v] of Object.entries(value)) {
        if (Object.hasOwn(properties, name)) validate(properties[name], v, `${at}.${name}`);
        else if (schema.additionalProperties !== true) fail(`has no "${name}"`);
      }
      return;
    }
    case "array":
      if (!Array.isArray(value)) fail("must be an array");
      if (schema.maxItems !== undefined && value.length > schema.maxItems) {
        fail(`has more than ${schema.maxItems} items`);
      }
      if (schema.items) value.forEach((v, i) => validate(schema.items, v, `${at}[${i}]`));
      return;
    case "string":
      if (typeof value !== "string") fail("must be a string");
      if (schema.enum && !schema.enum.includes(value)) fail(`must be one of ${schema.enum.join(", ")}`);
      if (schema.maxLength !== undefined && value.length > schema.maxLength) {
        fail(`is longer than ${schema.maxLength} characters`);
      }
      return;
    case "integer":
      if (!Number.isInteger(value)) fail("must be an integer");
      if (schema.minimum !== undefined && value < schema.minimum) fail(`is below ${schema.minimum}`);
      if (schema.maximum !== undefined && value > schema.maximum) fail(`is above ${schema.maximum}`);
      return;
    case "boolean":
      if (typeof value !== "boolean") fail("must be true or false");
      return;
    default:
      // A schema without a type accepts any JSON value.
      return;
  }
}

const string = (description, more = {}) => ({ type: "string", description, ...more });
const integer = (description, minimum, maximum) => ({
  type: "integer",
  description,
  minimum,
  maximum,
});
const object = (properties, required) => ({ type: "object", properties, required });
const segment = encodeURIComponent;

// --- Mail -------------------------------------------------------------------

// A header value as RFC 2047 words when it is not plain ASCII.
function headerWords(text) {
  if (/^[\x20-\x7e]*$/.test(text)) return text;
  const words = [];
  let chunk = "";
  for (const ch of text) {
    if (encoder.encode(chunk + ch).length > 45) {
      words.push(chunk);
      chunk = "";
    }
    chunk += ch;
  }
  words.push(chunk);
  return words.map((w) => `=?UTF-8?B?${base64(encoder.encode(w))}?=`).join("\r\n ");
}

// A plain-text message in the form the Gmail API accepts.
export function mailMessage({ to, cc, bcc, subject, body }) {
  const headers = [];
  for (const [name, value] of [
    ["To", to],
    ["Cc", cc],
    ["Bcc", bcc],
  ]) {
    if (value === undefined || value === "") continue;
    // A line break here would let the text add headers of its own.
    if (/[\r\n]/.test(value) || !/^[\x20-\x7e]*$/.test(value)) {
      throw new ToolError("invalid_arguments", `args.${name.toLowerCase()} is not an address list`);
    }
    headers.push(`${name}: ${value}`);
  }
  if (/[\r\n]/.test(subject)) {
    throw new ToolError("invalid_arguments", "args.subject has a line break");
  }
  const text = base64(encoder.encode(body)).replace(/.{76}/g, "$&\r\n");
  const message = [
    ...headers,
    `Subject: ${headerWords(subject)}`,
    "MIME-Version: 1.0",
    'Content-Type: text/plain; charset="UTF-8"',
    "Content-Transfer-Encoding: base64",
    "",
    text,
  ].join("\r\n");
  return base64url(encoder.encode(message));
}

// The useful part of a Gmail message: the API's own form nests the text in
// base64 inside a tree of parts.
function readableMessage(m) {
  const wanted = ["from", "to", "cc", "subject", "date"];
  const headers = {};
  for (const h of m.payload?.headers ?? []) {
    const name = String(h.name).toLowerCase();
    if (wanted.includes(name)) headers[name] = h.value;
  }
  const attachments = [];
  const bodies = {};
  const walk = (part) => {
    if (!part) return;
    if (part.filename) {
      attachments.push({ filename: part.filename, mimeType: part.mimeType, size: part.body?.size });
    } else if (part.body?.data && bodies[part.mimeType] === undefined) {
      bodies[part.mimeType] = part.body.data;
    }
    for (const p of part.parts ?? []) walk(p);
  };
  walk(m.payload);
  const data = bodies["text/plain"] ?? bodies["text/html"];
  let body = { text: "", truncated: false };
  try {
    if (data) body = clip(decoder.decode(fromBase64(data)));
  } catch {
    // A body that is not base64 is left out.
  }
  return {
    id: m.id,
    threadId: m.threadId,
    labelIds: m.labelIds,
    snippet: m.snippet,
    headers,
    body: body.text,
    bodyTruncated: body.truncated,
    attachments,
  };
}

// --- Tools ------------------------------------------------------------------

// Each tool names its provider and capability, says whether it changes
// anything (`kind`), describes its arguments, and turns them into requests to
// one fixed host. `api(method, base, path, {query, json})` adds the token.
const TOOL_LIST = [
  {
    name: "github_get",
    provider: "github",
    capability: "api",
    kind: "read",
    description:
      "Read from the GitHub REST API. `path` is the API path, such as /user, /repos/OWNER/REPO/issues or /search/issues; `query` holds the query parameters.",
    parameters: object(
      {
        path: string("API path, starting with /", { maxLength: 2000 }),
        query: { type: "object", description: "Query parameters", additionalProperties: true },
      },
      ["path"],
    ),
    run: (api, a) => {
      if (!a.path.startsWith("/")) {
        throw new ToolError("invalid_arguments", "args.path must start with /");
      }
      return api("GET", GITHUB_API, a.path, {
        query: a.query,
        headers: { accept: "application/vnd.github+json", "x-github-api-version": "2022-11-28" },
      });
    },
  },
  {
    name: "gmail_search",
    provider: "google",
    capability: "gmail",
    kind: "read",
    description:
      "Search the mailbox with Gmail's search syntax (from:, subject:, newer_than:2d, is:unread). Returns message ids; read one with gmail_get_message.",
    parameters: object(
      { q: string("Search query"), max_results: integer("Messages to return (default 25)", 1, 100) },
      ["q"],
    ),
    run: (api, a) =>
      api("GET", GMAIL_API, "/gmail/v1/users/me/messages", {
        query: { q: a.q, maxResults: a.max_results ?? 25 },
      }),
  },
  {
    name: "gmail_get_message",
    provider: "google",
    capability: "gmail",
    kind: "read",
    description: "Read one message: its headers, its text and the names of its attachments.",
    parameters: object({ id: string("Message id") }, ["id"]),
    run: async (api, a) => {
      const r = await api("GET", GMAIL_API, `/gmail/v1/users/me/messages/${segment(a.id)}`, {
        query: { format: "full" },
        limit: 4 * BODY_LIMIT,
      });
      return r.ok && r.body ? { ...r, body: readableMessage(r.body) } : r;
    },
  },
  {
    name: "gmail_list_labels",
    provider: "google",
    capability: "gmail",
    kind: "read",
    description: "List the mailbox's labels.",
    parameters: object({}, []),
    run: (api) => api("GET", GMAIL_API, "/gmail/v1/users/me/labels"),
  },
  {
    name: "gmail_send",
    provider: "google",
    capability: "gmail",
    kind: "write",
    description: "Send a plain-text email from the connected account.",
    parameters: object(
      {
        to: string("Recipients, separated by commas"),
        subject: string("Subject", { maxLength: 500 }),
        body: string("Text of the message", { maxLength: 200_000 }),
        cc: string("Copy recipients"),
        bcc: string("Hidden copy recipients"),
      },
      ["to", "subject", "body"],
    ),
    run: (api, a) =>
      api("POST", GMAIL_API, "/gmail/v1/users/me/messages/send", { json: { raw: mailMessage(a) } }),
  },
  {
    name: "drive_search",
    provider: "google",
    capability: "drive",
    kind: "read",
    description:
      "Search Google Drive with Drive's query syntax, such as name contains 'budget' or mimeType = 'application/vnd.google-apps.spreadsheet'.",
    parameters: object(
      { q: string("Drive query"), page_size: integer("Files to return (default 25)", 1, 100) },
      ["q"],
    ),
    run: (api, a) =>
      api("GET", DRIVE_API, "/drive/v3/files", {
        query: {
          q: a.q,
          pageSize: a.page_size ?? 25,
          fields: "files(id,name,mimeType,modifiedTime,webViewLink)",
        },
      }),
  },
  {
    name: "drive_get_file",
    provider: "google",
    capability: "drive",
    kind: "read",
    description:
      "Read a Drive file: its description and, for documents, sheets, slides and text files, its content as text.",
    parameters: object({ file_id: string("File id") }, ["file_id"]),
    run: async (api, a) => {
      const path = `/drive/v3/files/${segment(a.file_id)}`;
      const meta = await api("GET", DRIVE_API, path, {
        query: { fields: "id,name,mimeType,modifiedTime,size,webViewLink" },
      });
      if (!meta.ok || !meta.body) return meta;
      const type = String(meta.body.mimeType ?? "");
      const exported = {
        "application/vnd.google-apps.document": "text/plain",
        "application/vnd.google-apps.spreadsheet": "text/csv",
        "application/vnd.google-apps.presentation": "text/plain",
      }[type];
      const textual = /^text\/|json|xml|javascript|yaml|csv/.test(type);
      if (!exported && !textual) {
        return { ...meta, body: { ...meta.body, content: null, note: "content is not text" } };
      }
      const content = exported
        ? await api("GET", DRIVE_API, `${path}/export`, { query: { mimeType: exported }, raw: true })
        : await api("GET", DRIVE_API, path, { query: { alt: "media" }, raw: true });
      if (!content.ok) return content;
      const text = clip(content.text);
      return {
        ...meta,
        body: {
          ...meta.body,
          content: text.text,
          contentTruncated: text.truncated || content.truncated,
        },
      };
    },
  },
  {
    name: "sheets_read",
    provider: "google",
    capability: "sheets",
    kind: "read",
    description: "Read a range of a spreadsheet, such as Sheet1!A1:D20.",
    parameters: object(
      { spreadsheet_id: string("Spreadsheet id"), range: string("Range in A1 notation") },
      ["spreadsheet_id", "range"],
    ),
    run: (api, a) =>
      api(
        "GET",
        SHEETS_API,
        `/v4/spreadsheets/${segment(a.spreadsheet_id)}/values/${segment(a.range)}`,
      ),
  },
  {
    name: "sheets_append",
    provider: "google",
    capability: "sheets",
    kind: "write",
    description: "Add rows after the last row of a table in a spreadsheet.",
    parameters: object(
      {
        spreadsheet_id: string("Spreadsheet id"),
        range: string("Range that holds the table, such as Sheet1!A1"),
        values: {
          type: "array",
          description: "Rows, each an array of cell values",
          maxItems: 1000,
          items: { type: "array" },
        },
      },
      ["spreadsheet_id", "range", "values"],
    ),
    run: (api, a) =>
      api(
        "POST",
        SHEETS_API,
        `/v4/spreadsheets/${segment(a.spreadsheet_id)}/values/${segment(a.range)}:append`,
        { query: { valueInputOption: "USER_ENTERED" }, json: { values: a.values } },
      ),
  },
  {
    name: "sheets_update",
    provider: "google",
    capability: "sheets",
    kind: "write",
    description: "Replace the cells of a range in a spreadsheet.",
    parameters: object(
      {
        spreadsheet_id: string("Spreadsheet id"),
        range: string("Range in A1 notation"),
        values: {
          type: "array",
          description: "Rows, each an array of cell values",
          maxItems: 1000,
          items: { type: "array" },
        },
      },
      ["spreadsheet_id", "range", "values"],
    ),
    run: (api, a) =>
      api(
        "PUT",
        SHEETS_API,
        `/v4/spreadsheets/${segment(a.spreadsheet_id)}/values/${segment(a.range)}`,
        { query: { valueInputOption: "USER_ENTERED" }, json: { values: a.values } },
      ),
  },
];

// --- Browser ----------------------------------------------------------------

/// Whether `host` is on the list. An entry is a host name, `*.example.com` for
/// the hosts under a name, or `*` for every host.
export function hostAllowed(hosts, host) {
  return hosts.some(
    (h) => h === "*" || h === host || (h.startsWith("*.") && host.endsWith(h.slice(1))),
  );
}

// Reads an answer's body, at most `limit` bytes of it: `{bytes, more}`, where
// `more` says that there was more, which is not read. An answer is not
// taken into memory whole to find that it is too long: a file of Drive may
// be larger than the object's memory.
async function bodyOf(response, limit) {
  if (!response.body) return { bytes: new Uint8Array(0), more: false };
  const reader = response.body.getReader();
  const bytes = new Uint8Array(limit);
  let size = 0;
  for (;;) {
    const { done, value } = await reader.read();
    if (done) return { bytes: bytes.subarray(0, size), more: false };
    if (size + value.length > limit) {
      bytes.set(value.subarray(0, limit - size), size);
      await reader.cancel().catch(() => {});
      return { bytes, more: true };
    }
    bytes.set(value, size);
    size += value.length;
  }
}

// The page address of a browser tool, if the deployment allows its host.
function pageAddress(browser, text) {
  let url;
  try {
    url = new URL(text);
  } catch {
    throw new ToolError("invalid_arguments", "args.url is not a URL");
  }
  if (url.protocol !== "https:" && url.protocol !== "http:") {
    throw new ToolError("invalid_arguments", "args.url must be an http or https address");
  }
  if (url.username || url.password) {
    throw new ToolError("invalid_arguments", "args.url must not carry a user name");
  }
  if (!hostAllowed(browser.hosts, url.hostname)) {
    throw new ToolError("host_not_allowed", `the browser may not open ${url.hostname}`);
  }
  return url.toString();
}

// One action of the browser service, with its time counted against the
// budget. At most `limit` bytes of the answer are read: `more` says that
// there were more.
async function browse(browser, action, params, limit) {
  if ((await browser.meter.used()) >= browser.budgetMs) {
    throw new ToolError("browser_budget_spent", "this month's browser time is used up");
  }
  const started = browser.now();
  let response;
  try {
    response = await browser.quickAction(action, params);
  } catch (e) {
    throw new ToolError("provider_unreachable", `the browser did not answer: ${e.message}`);
  }
  let read;
  let failed;
  try {
    read = await bodyOf(response, limit);
  } catch (e) {
    failed = e;
  }
  // The service reports the time it bills; without that, the time waited.
  // It is counted also when the answer broke off.
  const reported = Number(response.headers.get("x-browser-ms-used"));
  const ms = Number.isFinite(reported) && reported > 0 ? reported : browser.now() - started;
  await browser.meter.add(Math.max(0, Math.round(ms)));
  if (failed) throw new ToolError("provider_unreachable", `the browser's answer broke off: ${failed.message}`);
  return { response, bytes: read.bytes, more: read.more, ms: Math.round(ms) };
}

// What the service says went wrong, as a tool result.
function browserFailure(response, bytes) {
  let body;
  try {
    body = JSON.parse(decoder.decode(bytes.subarray(0, BODY_LIMIT)));
  } catch {
    body = { message: decoder.decode(bytes.subarray(0, 2000)) };
  }
  return { ok: false, status: response.status >= 400 ? response.status : 502, body };
}

const BROWSER_TOOLS = [
  {
    name: "browser_fetch",
    provider: "browser",
    kind: "read",
    description:
      "Open a web page in a real browser, run its scripts, and return what it shows as Markdown text. Only some hosts are allowed.",
    parameters: object(
      {
        url: string("Address of the page", { maxLength: 2000 }),
        wait: string('"load" (default) or "network" to wait until the page stops loading data'),
      },
      ["url"],
    ),
    run: async (browser, a) => {
      const url = pageAddress(browser, a.url);
      const { done, ms } = await visit(browser, url, [], { html: true, loadMs: LOAD_MS, network: a.wait === "network" }, "the page");
      if (done.failed) return { ok: false, status: 502, body: { url: done.page.url, failed: done.failed, browserMs: ms } };
      if (done.html.length > PAGE_LIMIT) {
        throw new ToolError("result_too_large", `the page is more than ${PAGE_LIMIT >> 20} MiB`);
      }
      // The page as the session left it is made Markdown by the service,
      // from its text and not from its address: nothing is opened for it,
      // no script of the page runs and no request leaves.
      const made = await browse(
        browser,
        "markdown",
        { html: done.html, setJavaScriptEnabled: false, rejectRequestPattern: ["^https?:"] },
        PAGE_LIMIT,
      );
      if (!made.response.ok) return browserFailure(made.response, made.bytes);
      if (made.more) throw new ToolError("result_too_large", `the page is more than ${PAGE_LIMIT >> 20} MiB of text`);
      let markdown = decoder.decode(made.bytes);
      try {
        // The service may wrap the text as {success, result, meta}.
        const json = JSON.parse(markdown);
        if (json && typeof json.result === "string") {
          if (json.success === false) return browserFailure(made.response, made.bytes);
          markdown = json.result;
        }
      } catch {
        // Plain text.
      }
      const text = clip(markdown);
      return {
        ok: true,
        status: 200,
        body: { url: done.page.url, markdown: text.text, truncated: text.truncated, browserMs: ms + made.ms },
        // What the guest's command prints: the text itself.
        plain: text.text.endsWith("\n") ? text.text : `${text.text}\n`,
      };
    },
  },
  {
    name: "browser_screenshot",
    provider: "browser",
    kind: "read",
    description:
      "Open a web page in a real browser and return a PNG picture of it. In the sandbox, redirect the output to a file: tool browser_screenshot '{...}' > page.png",
    parameters: object(
      {
        url: string("Address of the page", { maxLength: 2000 }),
        full_page: { type: "boolean", description: "The whole page, not only the first screen: its first 4096 pixels of height" },
        width: integer("Width of the window in pixels (default 1280)", 320, 1920),
        height: integer("Height of the window in pixels (default 800)", 240, 1920),
        wait: string('"load" (default) or "network" to wait until the page stops loading data'),
      },
      ["url"],
    ),
    run: async (browser, a) => {
      const url = pageAddress(browser, a.url);
      const { done, ms } = await visit(
        browser,
        url,
        [],
        {
          picture: true,
          width: a.width,
          height: a.height,
          fullPage: a.full_page === true,
          loadMs: LOAD_MS,
          network: a.wait === "network",
        },
        "the page",
      );
      if (done.failed) return { ok: false, status: 502, body: { url: done.page.url, failed: done.failed, browserMs: ms } };
      const png = [0x89, 0x50, 0x4e, 0x47].every((b, i) => done.picture[i] === b);
      if (!png) return { ok: false, status: 502, body: { message: "the browser gave no picture" } };
      if (done.picture.length > IMAGE_LIMIT) {
        throw new ToolError("result_too_large", `the picture is ${done.picture.length} bytes; try without full_page`);
      }
      return { ok: true, status: 200, body: { url: done.page.url, bytes: done.picture.length, browserMs: ms }, binary: done.picture };
    },
  },
];

// --- Acting in a page -------------------------------------------------------

const KEYS = {
  Enter: { key: "Enter", code: "Enter", windowsVirtualKeyCode: 13, text: "\r" },
  Tab: { key: "Tab", code: "Tab", windowsVirtualKeyCode: 9 },
  Escape: { key: "Escape", code: "Escape", windowsVirtualKeyCode: 27 },
};

// The scripts run in the page. Arguments are passed as JSON, never pasted in
// as code.
const IN_PAGE = {
  point: (selector) => `(() => {
    const el = document.querySelector(${JSON.stringify(selector)});
    if (!el) return null;
    el.scrollIntoView({ block: "center", inline: "center" });
    const r = el.getBoundingClientRect();
    return { x: r.left + r.width / 2, y: r.top + r.height / 2 };
  })()`,
  fill: (selector, value) => `(() => {
    const el = document.querySelector(${JSON.stringify(selector)});
    if (!el) return false;
    const value = ${JSON.stringify(value)};
    el.focus();
    if (el.isContentEditable) {
      el.textContent = value;
    } else {
      const proto = el instanceof HTMLTextAreaElement ? HTMLTextAreaElement.prototype
        : el instanceof HTMLSelectElement ? HTMLSelectElement.prototype
        : HTMLInputElement.prototype;
      const set = Object.getOwnPropertyDescriptor(proto, "value")?.set;
      if (set) set.call(el, value); else el.value = value;
    }
    el.dispatchEvent(new Event("input", { bubbles: true }));
    el.dispatchEvent(new Event("change", { bubbles: true }));
    return true;
  })()`,
  exists: (selector) => `!!document.querySelector(${JSON.stringify(selector)})`,
  state: `document.readyState`,
  html: `document.documentElement ? document.documentElement.outerHTML : ""`,
  page: `({ url: location.href, title: document.title, text: document.body ? document.body.innerText : "" })`,
};

// Opens `url` in a session of its own and carries out `steps` there (`act`),
// with the time counted against the budget and the session closed whatever
// comes of it. Every page a tool shows is opened this way: a session may
// reach only the hosts of the list (its guardrails, `browserSession` in
// index.js), also when a page sends it on, which the service's quick
// actions do not hold a page to. Where it ended must be a page of the list
// too. `what` names what led there, for the refusal.
async function visit(browser, url, steps, want, what) {
  if ((await browser.meter.used()) >= browser.budgetMs) {
    throw new ToolError("browser_budget_spent", "this month's browser time is used up");
  }
  const started = browser.now();
  let cdp;
  let done;
  try {
    cdp = await browser.session();
    done = await act(cdp, browser.sleep, browser.now, url, steps, want);
  } catch (e) {
    if (e instanceof ToolError) throw e;
    throw new ToolError("provider_unreachable", `the browser failed: ${e.message}`);
  } finally {
    // The session is billed until it is closed.
    await cdp?.close().catch(() => {});
    await browser.meter.add(Math.max(0, browser.now() - started));
  }
  try {
    // Where the page was when its content was taken, and where it is after.
    for (const address of [done.from ?? done.page.url, done.page.url]) pageAddress(browser, address);
  } catch {
    throw new ToolError("host_not_allowed", `${what} led to a host the browser may not open`);
  }
  return { done, ms: browser.now() - started };
}

// Carries out the steps in an open browser session. `cdp.send(method, params)`
// is the Chrome DevTools Protocol; `sleep(ms)` waits. `want` says what is
// returned besides the page's address, title and text: `picture` (of the
// window of `width` by `height`, or with `fullPage` of the whole page) and
// `html`; with `loadMs`, that a page which has not loaded in that time is a
// failure; and with `network`, that the page is then given time to end its
// requests.
async function act(cdp, sleep, clock, url, steps, want) {
  const deadline = clock() + ACT_MS;
  const evaluate = async (expression) => {
    const r = await cdp.send("Runtime.evaluate", { expression, returnByValue: true, awaitPromise: true });
    if (r.exceptionDetails) throw new Error("the page's script failed");
    return r.result?.value;
  };
  // Waits until the page has finished loading. While a new page is coming the
  // old one cannot be asked, which shows as an error: ask again.
  // Whether it has, within `most` milliseconds.
  const settle = async (most = SETTLE_MS) => {
    await sleep(300);
    const until = Math.min(deadline, clock() + most);
    for (;;) {
      try {
        if ((await evaluate(IN_PAGE.state)) === "complete") return true;
      } catch {
        // Between two pages.
      }
      if (clock() >= until) return false;
      await sleep(200);
    }
  };
  const key = async (name) => {
    const k = KEYS[name];
    await cdp.send("Input.dispatchKeyEvent", { type: "keyDown", ...k });
    await cdp.send("Input.dispatchKeyEvent", { type: "keyUp", key: k.key, code: k.code, windowsVirtualKeyCode: k.windowsVirtualKeyCode });
  };

  // The requests of the page that are under way, by the browser's own
  // word: one that has no answer yet is in no list the page could be asked.
  const under = new Set();
  if (want.network) {
    cdp.on("Network.requestWillBeSent", (e) => void under.add(e.requestId));
    for (const over of ["Network.loadingFinished", "Network.loadingFailed"]) {
      cdp.on(over, (e) => void under.delete(e.requestId));
    }
    await cdp.send("Network.enable");
  }
  // Waits until at most two requests have been under way for half a second.
  const quiet = async () => {
    const until = Math.min(deadline, clock() + SETTLE_MS);
    let since = null;
    for (;;) {
      const now = clock();
      since = under.size > 2 ? null : (since ?? now);
      if ((since !== null && now - since >= 500) || now >= until) return;
      await sleep(100);
    }
  };

  await cdp.send("Emulation.setDeviceMetricsOverride", {
    width: want.width ?? 1280,
    height: want.height ?? 800,
    deviceScaleFactor: 1,
    mobile: false,
  });
  const gone = await cdp.send("Page.navigate", { url });
  if (gone.errorText) {
    // No page came of it: what is said of the page is the address asked for.
    return { failed: { step: 0, error: `the page did not open: ${gone.errorText}` }, page: { url, title: "", text: "" } };
  }
  // A page that is read is read whole: one that has not loaded in the time
  // a page is given is no result. Steps go on with what there is.
  const loaded = await settle(want.loadMs);
  if (!loaded && want.loadMs) {
    return {
      failed: { step: 0, error: `the page did not finish loading in ${want.loadMs / 1000} s` },
      page: { url, title: "", text: "" },
    };
  }
  if (want.network) await quiet();

  let failed = null;
  for (let i = 0; i < steps.length && !failed; i++) {
    const step = steps[i];
    const stop = (error) => {
      failed = { step: i + 1, action: step.action, error };
    };
    if (clock() >= deadline) {
      stop("the time for this call is used up");
    } else if (step.action === "fill") {
      if (!(await evaluate(IN_PAGE.fill(step.selector, step.value ?? "")))) stop(`nothing matches ${step.selector}`);
    } else if (step.action === "click") {
      const at = await evaluate(IN_PAGE.point(step.selector));
      if (!at) {
        stop(`nothing matches ${step.selector}`);
      } else {
        const mouse = { x: at.x, y: at.y, button: "left", clickCount: 1 };
        await cdp.send("Input.dispatchMouseEvent", { type: "mouseMoved", x: at.x, y: at.y });
        await cdp.send("Input.dispatchMouseEvent", { type: "mousePressed", ...mouse });
        await cdp.send("Input.dispatchMouseEvent", { type: "mouseReleased", ...mouse });
        await settle();
      }
    } else if (step.action === "press") {
      await key(step.key);
      await settle();
    } else if (step.action === "wait_for") {
      const until = Math.min(deadline, clock() + SETTLE_MS);
      let found = false;
      for (;;) {
        try {
          found = await evaluate(IN_PAGE.exists(step.selector));
        } catch {
          // Between two pages.
        }
        if (found || clock() >= until) break;
        await sleep(200);
      }
      if (!found) stop(`${step.selector} did not appear`);
    } else {
      await sleep(Math.min(step.ms ?? 1000, 5000));
    }
  }
  // Where the page is before anything of it is taken, and again after it
  // (below): what is returned is of a page between the two.
  const before = await evaluate(IN_PAGE.page).catch(() => ({ url, title: "", text: "" }));
  let picture;
  if (want.picture && !failed) {
    if (want.fullPage) {
      // The whole page: the window is made as high as the page, to a height
      // that keeps the picture within reason.
      const layout = await cdp.send("Page.getLayoutMetrics");
      const size = layout.cssContentSize ?? layout.contentSize;
      if (size) {
        await cdp.send("Emulation.setDeviceMetricsOverride", {
          width: want.width ?? 1280,
          height: Math.max(1, Math.min(Math.ceil(size.height), FULL_PAGE_PX)),
          deviceScaleFactor: 1,
          mobile: false,
        });
        await sleep(200);
      }
    }
    let shot;
    try {
      shot = await cdp.send("Page.captureScreenshot", { format: "png" });
    } catch (e) {
      // A picture of a megabyte or so does not come back over the session's
      // connection: the browser makes none, or its answer is lost (measured
      // on Cloudflare, 31 December 2026, with long pages).
      if (!want.fullPage) throw e;
      throw new ToolError("result_too_large", "the picture of the whole page is too large for the browser to hand over; try without full_page, or a smaller width");
    }
    picture = fromBase64(shot.data);
  }
  const html = want.html && !failed ? String(await evaluate(IN_PAGE.html)) : undefined;
  const page = want.picture || want.html ? await evaluate(IN_PAGE.page).catch(() => before) : before;
  return { failed, page: { ...before, url: page.url }, from: before.url, picture, html };
}

const STEP = {
  type: "object",
  properties: {
    action: { type: "string", enum: ["fill", "click", "press", "wait_for", "wait"], description: "What to do" },
    selector: string("CSS selector of the element, for fill, click and wait_for", { maxLength: 500 }),
    value: string("Text to put in the field, for fill", { maxLength: 10_000 }),
    key: { type: "string", enum: Object.keys(KEYS), description: "Key to press, for press" },
    ms: integer("Milliseconds to wait, for wait", 0, 5000),
  },
  required: ["action"],
};

BROWSER_TOOLS.push({
  name: "browser_act",
  provider: "browser",
  kind: "write",
  description:
    'Open a web page in a real browser and act in it: fill fields, click, press keys. `steps` run in order, for example [{"action":"fill","selector":"input[name=q]","value":"tea"},{"action":"press","key":"Enter"}]. Returns the text of the page the steps ended on, or a PNG of it with "output":"screenshot". Each call starts from `url` with a fresh browser: nothing is remembered between calls.',
  parameters: object(
    {
      url: string("Address of the page to start on", { maxLength: 2000 }),
      steps: { type: "array", description: "The steps, in order", maxItems: STEP_LIMIT, items: STEP },
      output: { type: "string", enum: ["text", "screenshot"], description: 'What to return (default "text")' },
    },
    ["url", "steps"],
  ),
  run: async (browser, a) => {
    const url = pageAddress(browser, a.url);
    a.steps.forEach((step, i) => {
      const needs = { fill: "selector", click: "selector", wait_for: "selector", press: "key" }[step.action];
      if (needs && step[needs] === undefined) {
        throw new ToolError("invalid_arguments", `args.steps[${i}] needs "${needs}"`);
      }
    });
    const { done, ms } = await visit(browser, url, a.steps, { picture: a.output === "screenshot" }, "the steps");
    const text = clip(done.page.text ?? "");
    const body = { url: done.page.url, title: done.page.title, browserMs: ms };
    if (done.failed) {
      return { ok: false, status: 422, body: { ...body, failed: done.failed, text: text.text } };
    }
    if (done.picture) {
      if (done.picture.length > IMAGE_LIMIT) {
        throw new ToolError("result_too_large", `the picture is ${done.picture.length} bytes`);
      }
      return { ok: true, status: 200, body: { ...body, bytes: done.picture.length }, binary: done.picture };
    }
    return {
      ok: true,
      status: 200,
      body: { ...body, text: text.text, truncated: text.truncated },
      plain: text.text.endsWith("\n") ? text.text : `${text.text}\n`,
    };
  },
});

// --- Search -----------------------------------------------------------------

const SEARCH_TOOLS = [
  {
    name: "web_search",
    provider: "search",
    kind: "read",
    description:
      "Search the web. Returns titles, addresses and short descriptions; open a result with browser_fetch if its host is allowed.",
    parameters: object(
      { q: string("What to search for", { maxLength: 400 }), count: integer("Results to return (default 5)", 1, 10) },
      ["q"],
    ),
    run: async (search, a) => {
      // The search is counted before it is made, in the step that looks
      // whether there is one left: searches at the same time cannot all
      // take the last. Every request the service answered stays counted,
      // whatever the answer, also one that cannot be read; one the service
      // did not answer is given back.
      const counted = await search.meter.take(search.budget);
      if (!counted) throw new ToolError("search_budget_spent", "this month's searches are used up");
      let response;
      try {
        response = await search.websearch(a.q, a.count ?? 5);
      } catch (e) {
        await search.meter.give(counted);
        throw new ToolError("provider_unreachable", `the search service failed: ${e.message}`);
      }
      let json;
      try {
        json = await response.json();
      } catch (e) {
        throw new ToolError("provider_unreachable", `the search service's answer was not understood: ${e.message}`);
      }
      if (!response.ok || !Array.isArray(json?.items)) {
        const error = json?.error?.message ?? json?.errors?.[0]?.message ?? "refused";
        return { ok: false, status: response.ok ? 502 : response.status, body: { error: String(error) } };
      }
      const results = json.items.map((r) => ({
        title: String(r.title ?? ""),
        url: String(r.url ?? ""),
        description: String(r.description ?? ""),
      }));
      return { ok: true, status: 200, body: { query: a.q, results } };
    },
  },
];

/// Every tool by name.
export const TOOLS = new Map(
  [...TOOL_LIST, ...BROWSER_TOOLS, ...SEARCH_TOOLS].map((t) => [t.name, t]),
);

// --- Grants and calls -------------------------------------------------------

/// Checks the grants of a request and gives them one form:
/// `{provider: {token, capabilities}}`. A grant is `{"token": "..."}`,
/// optionally with `"capabilities": [...]`; without, it covers all of the
/// provider's.
export function readGrants(grants) {
  const out = {};
  if (grants === undefined || grants === null) return out;
  if (typeof grants !== "object" || Array.isArray(grants)) {
    throw new ToolError("invalid_grants", "grants must be an object keyed by provider");
  }
  for (const [id, grant] of Object.entries(grants)) {
    if (!Object.hasOwn(PROVIDERS, id)) {
      throw new ToolError("invalid_grants", `there is no provider "${id}"`);
    }
    const known = Object.keys(PROVIDERS[id].capabilities);
    const token = grant?.token;
    // The token becomes a header: it must be one word of visible characters.
    if (typeof token !== "string" || !/^[\x21-\x7e]{1,4096}$/.test(token)) {
      throw new ToolError("invalid_grants", `grants.${id}.token is not an access token`);
    }
    const capabilities = grant.capabilities ?? known;
    if (!Array.isArray(capabilities) || capabilities.some((c) => !known.includes(c))) {
      throw new ToolError(
        "invalid_grants",
        `grants.${id}.capabilities may hold ${known.join(", ")}`,
      );
    }
    out[id] = { token, capabilities };
  }
  return out;
}

/// The tools and the record of their calls.
///
/// `sql.exec(query, ...values)` returns the rows as an iterable of objects;
/// `now()` is milliseconds since 1970. `browser`, if the deployment has one, is
/// `{quickAction(action, params) -> Response, session() -> {send, close},
/// sleep(ms), hosts, budgetMs, meter}`, where `meter.used()` and
/// `meter.add(ms)` keep the month's browser time. `search`, if the deployment
/// has the service, is `{websearch(query, limit) -> Response, budget, meter}`,
/// counting searches the same way.
export class Tools {
  constructor({ sql, fetch, now, browser, search }) {
    this.search = search?.budget > 0 ? search : null;
    this.sql = sql;
    this.fetch = fetch;
    this.now = now;
    this.browser = browser?.hosts.length ? { ...browser, now } : null;
    sql.exec(
      "CREATE TABLE IF NOT EXISTS tool_calls (id INTEGER PRIMARY KEY AUTOINCREMENT, at INTEGER, tool TEXT, kind TEXT, origin TEXT, outcome TEXT)",
    );
  }

  seconds() {
    return Math.floor(this.now() / 1000);
  }

  /// The tools that `grants` (as `readGrants` returns them) allow; without
  /// `grants`, every tool there is.
  list(grants) {
    const granted = TOOL_LIST.filter(
      (t) => grants === undefined || grants[t.provider]?.capabilities.includes(t.capability),
    ).map((t) => ({
      name: t.name,
      description: t.description,
      kind: t.kind,
      provider: t.provider,
      capability: t.capability,
      scopes: PROVIDERS[t.provider].capabilities[t.capability],
      parameters: t.parameters,
    }));
    // The browser tools need no grant: they are there if the deployment has
    // a browser and a list of hosts.
    const browser = (this.browser ? BROWSER_TOOLS : []).map((t) => ({
      name: t.name,
      description: t.description,
      kind: t.kind,
      provider: t.provider,
      hosts: this.browser.hosts,
      parameters: t.parameters,
    }));
    const search = (this.search ? SEARCH_TOOLS : []).map((t) => ({
      name: t.name,
      description: t.description,
      kind: t.kind,
      provider: t.provider,
      parameters: t.parameters,
    }));
    return [...granted, ...browser, ...search];
  }

  // One request to a provider, with the token added. The host is fixed by the
  // tool; arguments only reach the path and the query.
  async api(token, method, base, path, { query, json, headers, raw, limit = BODY_LIMIT } = {}) {
    const url = new URL(base + path);
    if (url.origin !== base) throw new ToolError("invalid_arguments", "the path leaves the provider");
    for (const [name, value] of Object.entries(query ?? {})) {
      if (value !== undefined && value !== null) url.searchParams.set(name, String(value));
    }
    let response;
    try {
      response = await this.fetch(url.toString(), {
        method,
        // A redirect is returned, not followed: the token goes to one host.
        redirect: "manual",
        headers: {
          authorization: `Bearer ${token}`,
          "user-agent": "agentexes-sandbox",
          ...(json === undefined ? {} : { "content-type": "application/json" }),
          ...headers,
        },
        body: json === undefined ? undefined : JSON.stringify(json),
      });
    } catch {
      throw new ToolError("provider_unreachable", `${url.hostname} did not answer`);
    }
    let read;
    try {
      read = await bodyOf(response, limit);
    } catch {
      throw new ToolError("provider_unreachable", `the answer of ${url.hostname} broke off`);
    }
    const truncated = read.more;
    const text = decoder.decode(read.bytes);
    const result = { ok: response.ok, status: response.status };
    if (raw || truncated) return { ...result, text, truncated };
    try {
      return { ...result, body: text === "" ? null : JSON.parse(text) };
    } catch {
      return { ...result, text, truncated };
    }
  }

  record(tool, kind, origin, outcome) {
    this.sql.exec(
      "INSERT INTO tool_calls (at, tool, kind, origin, outcome) VALUES (?, ?, ?, ?, ?)",
      this.seconds(),
      tool,
      kind,
      origin,
      outcome,
    );
    this.sql.exec(
      "DELETE FROM tool_calls WHERE id <= (SELECT MAX(id) FROM tool_calls) - ?",
      RECORD_ROWS,
    );
  }

  /// The latest tool calls, newest first. Arguments and results are not kept.
  calls(limit = 100) {
    return [
      ...this.sql.exec(
        "SELECT at, tool, kind, origin, outcome FROM tool_calls ORDER BY id DESC LIMIT ?",
        Math.max(1, Math.min(RECORD_ROWS, Number(limit) || 100)),
      ),
    ];
  }

  /// The latest tool calls, newest first. Arguments and results are not kept.
  calls(limit = 100) {
    return [
      ...this.sql.exec(
        "SELECT at, tool, kind, origin, outcome FROM tool_calls ORDER BY id DESC LIMIT ?",
        Math.max(1, Math.min(RECORD_ROWS, Number(limit) || 100)),
      ),
    ];
  }

  /// Calls a tool with the token of its provider's grant. `origin` says who
  /// asked ("api" or "guest"); a tool that changes something runs only if
  /// `allowWrites` is set. A token the provider no longer accepts shows as
  /// the provider's own answer, status 401: renewing it is the platform's work.
  async call(name, args, { grants, origin, allowWrites }) {
    const tool = TOOLS.get(String(name));
    if (!tool) throw new ToolError("unknown_tool", `there is no tool "${name}"`);
    let outcome = "error";
    try {
      if (tool.provider === "search") {
        if (!this.search) throw new ToolError("not_available", "this deployment has no search service");
        validate(tool.parameters, args ?? {});
        const result = await tool.run(this.search, args ?? {});
        outcome = String(result.status);
        return result;
      }
      if (tool.provider === "browser") {
        if (!this.browser) {
          throw new ToolError("not_available", "this deployment has no browser, or no allowed hosts");
        }
        if (tool.kind === "write" && !allowWrites) {
          throw new ToolError("writes_not_allowed", `${tool.name} acts in a page and was not allowed`);
        }
        validate(tool.parameters, args ?? {});
        const result = await tool.run(this.browser, args ?? {});
        outcome = String(result.status);
        return result;
      }
      const grant = grants[tool.provider];
      if (!grant?.capabilities.includes(tool.capability)) {
        throw new ToolError(
          "not_granted",
          `${tool.name} needs a ${tool.provider} grant with the capability "${tool.capability}"`,
        );
      }
      if (tool.kind === "write" && !allowWrites) {
        throw new ToolError("writes_not_allowed", `${tool.name} changes data and was not allowed`);
      }
      validate(tool.parameters, args ?? {});
      const result = await tool.run((...request) => this.api(grant.token, ...request), args ?? {});
      outcome = String(result.status);
      return result;
    } catch (e) {
      if (e instanceof ToolError) outcome = e.code;
      throw e;
    } finally {
      this.record(tool.name, tool.kind, origin, outcome);
    }
  }
}
