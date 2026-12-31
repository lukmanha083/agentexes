// The guest's `http` command: requests to other systems, made by the Worker
// for a guest program, which has no sockets (contract 02; specification
// §5.11).
//
//   http [get|head|post|put|patch|delete] URL [-H 'Name: value']... [-d DATA] [-j JSON] [-i]
//   http-body METHOD URL [-H ...] [-i]      the request's body is standard input
//   http-get URL                            as `http get URL`
//
// The rules, all of them kept in `request` below, through which every
// request of a guest goes:
//
// - The address is https, names a host (not a number), and the host is in
//   the deployment's list `ALLOWED_HOSTS`. A redirect is followed only to a
//   host of the list, and checked like the first address.
// - Anything but GET and HEAD changes something elsewhere and needs
//   "allowWrites" of the request, as the tools do; such a command is also
//   not run again after a restart of the object.
// - Headers the caller sent with the request for a host (`http.headers`)
//   are added for that host alone, win over the guest's, and are never
//   printed: `-i` leaves out what a server echoes of them only by not being
//   able to; see the contract, §4.
// - A command makes at most MAX_REQUESTS requests; an answer is at most
//   MAX_RESPONSE_BYTES and a body sent at most MAX_BODY_BYTES; a request
//   that takes longer than TIMEOUT_MS fails.

/** The most requests one command of `exec` may make. */
export const MAX_REQUESTS = 32;
/** The largest answer taken, in bytes; a larger one is refused, not cut. */
export const MAX_RESPONSE_BYTES = 8 << 20;
/** The largest body sent, in bytes. */
export const MAX_BODY_BYTES = 1 << 20;
/** How long one request may take, redirects included, in milliseconds. */
export const TIMEOUT_MS = 20_000;
/** How many redirects are followed. */
export const MAX_REDIRECTS = 5;

const METHODS = ["GET", "HEAD", "POST", "PUT", "PATCH", "DELETE"];
// Headers a guest may not set: they belong to the connection or would lie
// about where the request comes from.
const FORBIDDEN = /^(host|content-length|connection|transfer-encoding|upgrade|cf-.*|x-forwarded-.*|x-real-ip)$/;
const encoder = new TextEncoder();

/**
 * The list of hosts a deployment allows, from its variable: names separated
 * by commas. `*.example.com` allows every name under example.com (not
 * example.com itself), and `*` every public host.
 */
export function hostList(text) {
  return String(text ?? "")
    .split(",")
    .map((h) => h.trim().toLowerCase())
    .filter((h) => h === "*" || /^(\*\.)?[a-z0-9]([a-z0-9-]*[a-z0-9])?(\.[a-z0-9]([a-z0-9-]*[a-z0-9])?)+$/.test(h));
}

// Whether `host` may be asked. Never a number (IPv4 or IPv6), a name without
// a dot, or a name that by convention is not public: `*` does not open them.
function allowed(host, hosts) {
  if (!host.includes(".") || /^[\d.]+$/.test(host) || host.includes(":") || host.startsWith("[")) return false;
  if (/(^|\.)(localhost|local|internal|lan|home|corp|test|invalid|onion)$/.test(host)) return false;
  return hosts.some((h) => h === "*" || h === host || (h.startsWith("*.") && host.endsWith(h.slice(1))));
}

// The address `text` if a guest may ask it, or a message why not.
function address(text, hosts) {
  let url;
  try {
    url = new URL(text);
  } catch {
    return { error: `not a URL: ${text}` };
  }
  if (url.protocol !== "https:") return { error: `only https addresses: ${url.protocol}//${url.host}` };
  if (url.username || url.password) return { error: "a name or password in the address is not taken: send a header" };
  if (url.port && url.port !== "443") return { error: `only port 443: ${url.host}` };
  const host = url.hostname.toLowerCase();
  if (!allowed(host, hosts)) return { error: `${host} is not an allowed host` };
  return { url, host };
}

// The headers the caller gave for `host`, with lower-case names.
function granted(secrets, host) {
  const out = {};
  const forHost = secrets && typeof secrets === "object" ? secrets[host] : undefined;
  if (forHost && typeof forHost === "object") {
    for (const [name, value] of Object.entries(forHost)) {
      if (typeof value === "string") out[name.toLowerCase()] = value;
    }
  }
  return out;
}

// Reads an answer's body, at most `limit` bytes; null if it is longer.
async function bodyOf(response, limit) {
  if (!response.body) return new Uint8Array(0);
  const reader = response.body.getReader();
  const parts = [];
  let size = 0;
  for (;;) {
    const { done, value } = await reader.read();
    if (done) break;
    size += value.length;
    if (size > limit) {
      await reader.cancel();
      return null;
    }
    parts.push(value);
  }
  const all = new Uint8Array(size);
  let at = 0;
  for (const part of parts) {
    all.set(part, at);
    at += part.length;
  }
  return all;
}

/**
 * Makes one request for a guest and returns `{response, body}` or `{error}`.
 * `state` is of one command: `{hosts, secrets, allowWrites, used}`, where
 * `used` counts its requests. `doFetch` is `fetch`, or a stand-in in tests.
 */
export async function request({ method, url: text, headers, body }, state, doFetch = fetch) {
  if (state.hosts.length === 0) return { error: "this deployment allows no hosts (ALLOWED_HOSTS)" };
  if (method !== "GET" && method !== "HEAD" && !state.allowWrites) {
    return { error: `${method} changes something elsewhere: the request must allow it ("allowWrites": true)` };
  }
  if (body && body.length > MAX_BODY_BYTES) return { error: `a body is at most ${MAX_BODY_BYTES >> 20} MiB` };
  const signal = AbortSignal.timeout(TIMEOUT_MS);
  let next = text;
  for (let hop = 0; hop <= MAX_REDIRECTS; hop++) {
    const to = address(next, state.hosts);
    if (to.error) return { error: hop ? `redirected to what is not allowed: ${to.error}` : to.error };
    if (state.used >= MAX_REQUESTS) return { error: `a command makes at most ${MAX_REQUESTS} requests` };
    state.used += 1;
    const sent = new Headers({ "user-agent": "agentexes-sandbox" });
    for (const [name, value] of headers) sent.set(name, value);
    for (const [name, value] of Object.entries(granted(state.secrets, to.host))) sent.set(name, value);
    let response;
    try {
      response = await doFetch(to.url.href, { method, headers: sent, body, redirect: "manual", signal });
    } catch (e) {
      return { error: signal.aborted ? `no answer in ${TIMEOUT_MS / 1000} s` : `${to.host}: ${e.message}` };
    }
    const location = response.headers.get("location");
    if (response.status >= 300 && response.status < 400 && location) {
      // Only what reads is sent on: a redirected change would be sent twice
      // or to another place than its caller allowed.
      if (method !== "GET" && method !== "HEAD") return { error: `${method} was redirected (status ${response.status}) and is not sent on` };
      await response.body?.cancel();
      try {
        next = new URL(location, to.url).href;
      } catch {
        return { error: `${to.host} redirected to what is not an address` };
      }
      continue;
    }
    let bytes;
    try {
      bytes = await bodyOf(response, MAX_RESPONSE_BYTES);
    } catch (e) {
      return { error: signal.aborted ? `no answer in ${TIMEOUT_MS / 1000} s` : `${to.host}: ${e.message}` };
    }
    if (bytes === null) return { error: `the answer is more than ${MAX_RESPONSE_BYTES >> 20} MiB` };
    return { response, body: bytes, secret: Object.values(granted(state.secrets, to.host)) };
  }
  return { error: `more than ${MAX_REDIRECTS} redirects` };
}

const USAGE =
  "usage: http [get|head|post|put|patch|delete] URL [-H 'Name: value']... [-d DATA | -j JSON] [-i]\n" +
  "       http-body METHOD URL [-H 'Name: value']... [-i] < body\n" +
  "  -H  a header     -d  a body, as it is     -j  a body of JSON     -i  print the status and headers first\n" +
  "  exit: 0 for a status below 400, 22 for 400 and above (the body is printed all the same), 1 refused or failed\n";

/**
 * The command itself: `argv` as the guest gave it, `stdin` for `http-body`.
 * Answers [exit code, standard output, standard error].
 */
export async function httpCommand(argv, stdin, state, doFetch = fetch) {
  const name = argv[0];
  const fail = (code, message) => [code, "", `${name}: ${message}\n`];
  const args = argv.slice(1);
  if (args.length === 0 || args[0] === "--help" || args[0] === "-h") return [args.length ? 0 : 2, "", USAGE];
  let method = "GET";
  // Whether the guest named the method: a body without one is a POST.
  const named = METHODS.includes(args[0].toUpperCase());
  if (named) method = args.shift().toUpperCase();
  else if (name === "http-body") return [2, "", USAGE];
  const headers = [];
  let url;
  let body;
  let show = false;
  while (args.length) {
    const arg = args.shift();
    if (arg === "-i") show = true;
    else if (arg === "-H" || arg === "-d" || arg === "-j") {
      const value = args.shift();
      if (value === undefined) return [2, "", USAGE];
      if (arg === "-H") {
        const at = value.indexOf(":");
        const header = value.slice(0, at).trim().toLowerCase();
        if (at < 1 || !/^[a-z0-9!#$%&'*+.^_`|~-]+$/.test(header)) return fail(2, `not a header: ${value}`);
        if (FORBIDDEN.test(header)) return fail(2, `the header ${header} cannot be set`);
        const text = value.slice(at + 1).trim();
        if (/[\r\n\0]/.test(text)) return fail(2, `not a header: ${header}`);
        headers.push([header, text]);
      } else {
        if (body !== undefined || name === "http-body") return fail(2, "one body only");
        if (arg === "-j") {
          try {
            JSON.parse(value);
          } catch {
            return fail(2, "the argument of -j is not JSON");
          }
          headers.unshift(["content-type", "application/json"]);
        }
        body = encoder.encode(value);
      }
    } else if (arg.startsWith("-")) return fail(2, `no option ${arg}\n${USAGE.trimEnd()}`);
    else if (url === undefined) url = arg;
    else return [2, "", USAGE];
  }
  if (url === undefined) return [2, "", USAGE];
  if (name === "http-body") body = stdin;
  if (body !== undefined && (method === "GET" || method === "HEAD")) {
    if (named) return fail(2, `${method} takes no body`);
    method = "POST";
  }

  const r = await request({ method, url, headers, body }, state, doFetch);
  if (r.error) return fail(1, r.error);
  let out = r.body;
  if (show) {
    const lines = [`HTTP ${r.response.status}`];
    for (const [header, value] of r.response.headers) {
      // A server that hands back a header the caller granted does not get
      // it shown here.
      if (header === "set-cookie" || r.secret.some((s) => s && value.includes(s))) continue;
      lines.push(`${header}: ${value}`);
    }
    const head = encoder.encode(`${lines.join("\n")}\n\n`);
    out = new Uint8Array(head.length + r.body.length);
    out.set(head);
    out.set(r.body, head.length);
  }
  const bad = r.response.status >= 400;
  return [bad ? 22 : 0, out, bad ? `${name}: status ${r.response.status}\n` : ""];
}
