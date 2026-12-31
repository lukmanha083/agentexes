// Tests of http.js, the guest's `http` command, with a stand-in for `fetch`.
// Run: node --test worker/test/*.test.mjs

import assert from "node:assert/strict";
import { test } from "node:test";
import { hostList, httpCommand, MAX_REQUESTS, MAX_RESPONSE_BYTES } from "../src/http.js";

const decoder = new TextDecoder();
const text = (v) => (typeof v === "string" ? v : decoder.decode(v));

// A stand-in for `fetch` that answers from `routes` (address -> answer or
// function) and notes what it was asked.
function net(routes) {
  const asked = [];
  const doFetch = async (url, init) => {
    asked.push({ url, method: init.method, headers: Object.fromEntries(init.headers), body: init.body, redirect: init.redirect });
    const route = routes[url];
    if (!route) throw new Error("no such place");
    return typeof route === "function" ? route(init) : route;
  };
  return { asked, doFetch };
}
const state = (more = {}) => ({ hosts: ["api.example.com"], secrets: {}, allowWrites: false, used: 0, ...more });
const json = (value, status = 200, headers = {}) =>
  new Response(JSON.stringify(value), { status, headers: { "content-type": "application/json", ...headers } });

test("the list of hosts takes names, names under a name, and the star, and nothing else", () => {
  assert.deepEqual(hostList(" api.example.com, *.Example.org ,*, 10.0.0.1x, http://x.y, localhost, a b.c,"), [
    "api.example.com",
    "*.example.org",
    "*",
    "10.0.0.1x",
  ]);
  assert.deepEqual(hostList(undefined), []);
});

test("a GET of an allowed host prints the body and exits with 0", async () => {
  const { asked, doFetch } = net({ "https://api.example.com/v1/items?q=a": json({ items: [1, 2] }) });
  const [code, out, err] = await httpCommand(["http", "https://api.example.com/v1/items?q=a"], "", state(), doFetch);
  assert.deepEqual([code, text(out), err], [0, '{"items":[1,2]}', ""]);
  assert.equal(asked[0].method, "GET");
  assert.equal(asked[0].redirect, "manual");
});

test("what is not allowed is refused before anything is sent", async () => {
  const { asked, doFetch } = net({});
  const refused = async (url, hosts = ["api.example.com"]) => {
    const [code, , err] = await httpCommand(["http", "get", url], "", state({ hosts }), doFetch);
    assert.equal(code, 1, url);
    return err;
  };
  assert.match(await refused("https://other.example.com/"), /not an allowed host/);
  assert.match(await refused("http://api.example.com/"), /only https/);
  assert.match(await refused("https://api.example.com:8443/"), /only port 443/);
  assert.match(await refused("https://user:pw@api.example.com/"), /name or password/);
  assert.match(await refused("nonsense"), /not a URL/);
  assert.match(await refused("https://api.example.com/", []), /allows no hosts/);
  // The star opens public names only.
  for (const url of [
    "https://127.0.0.1/",
    "https://10.0.0.8/",
    "https://[::1]/",
    "https://localhost/",
    "https://db.internal/",
    "https://printer.local/",
    "https://intranet/",
    "https://2130706433/",
  ]) {
    assert.match(await refused(url, ["*"]), /not an allowed host/, url);
  }
  assert.equal(asked.length, 0);
});

test("a name under an allowed name is allowed, the name itself and a look-alike are not", async () => {
  const { doFetch } = net({ "https://a.b.example.org/": json(1) });
  const hosts = ["*.example.org"];
  assert.equal((await httpCommand(["http", "https://a.b.example.org/"], "", state({ hosts }), doFetch))[0], 0);
  assert.equal((await httpCommand(["http", "https://example.org/"], "", state({ hosts }), doFetch))[0], 1);
  assert.equal((await httpCommand(["http", "https://badexample.org/"], "", state({ hosts }), doFetch))[0], 1);
});

test("a change needs allowWrites; with it a JSON body is sent as JSON", async () => {
  const { asked, doFetch } = net({ "https://api.example.com/v1/items": (init) => json({ got: decoder.decode(init.body) }, 201) });
  const argv = ["http", "post", "https://api.example.com/v1/items", "-j", '{"name":"x"}', "-H", "X-Trace: 7"];
  const [code, , err] = await httpCommand(argv, "", state(), doFetch);
  assert.equal(code, 1);
  assert.match(err, /allowWrites/);
  assert.equal(asked.length, 0);

  const [ok, out] = await httpCommand(argv, "", state({ allowWrites: true }), doFetch);
  assert.deepEqual([ok, text(out)], [0, '{"got":"{\\"name\\":\\"x\\"}"}']);
  assert.equal(asked[0].headers["content-type"], "application/json");
  assert.equal(asked[0].headers["x-trace"], "7");
  // A body without a method is a POST; a GET with a body is a mistake.
  await httpCommand(["http", "https://api.example.com/v1/items", "-d", "a=1"], "", state({ allowWrites: true }), doFetch);
  assert.equal(asked[1].method, "POST");
  assert.equal((await httpCommand(["http", "get", "https://api.example.com/v1/items", "-d", "a"], "", state(), doFetch))[0], 2);
  assert.equal((await httpCommand(["http", "-j", "{not json", "https://api.example.com/"], "", state(), doFetch))[0], 2);
});

test("http-body sends standard input", async () => {
  const { asked, doFetch } = net({ "https://api.example.com/upload": json({ ok: true }) });
  const body = new Uint8Array([1, 2, 3, 0, 255]);
  const [code] = await httpCommand(["http-body", "put", "https://api.example.com/upload"], body, state({ allowWrites: true }), doFetch);
  assert.equal(code, 0);
  assert.deepEqual([asked[0].method, [...asked[0].body]], ["PUT", [1, 2, 3, 0, 255]]);
  assert.equal((await httpCommand(["http-body", "https://api.example.com/upload"], body, state(), doFetch))[0], 2);
});

test("a status of 400 and above exits with 22 and still prints the body", async () => {
  const { doFetch } = net({ "https://api.example.com/missing": json({ error: "no such item" }, 404) });
  const [code, out, err] = await httpCommand(["http", "https://api.example.com/missing"], "", state(), doFetch);
  assert.deepEqual([code, text(out), err], [22, '{"error":"no such item"}', "http: status 404\n"]);
});

test("the caller's headers go to their host only, win over the guest's, and are not shown", async () => {
  const secrets = { "api.example.com": { Authorization: "Bearer s3cret-value" } };
  const { asked, doFetch } = net({
    "https://api.example.com/me": json({ me: 1 }, 200, { "x-echo": "you sent Bearer s3cret-value", "x-plain": "fine", "set-cookie": "a=b" }),
    "https://cdn.example.net/file": json({ file: 1 }),
  });
  const s = state({ hosts: ["api.example.com", "cdn.example.net"], secrets });
  const [code, out] = await httpCommand(["http", "https://api.example.com/me", "-i", "-H", "Authorization: Bearer the-guests"], "", s, doFetch);
  assert.equal(code, 0);
  assert.equal(asked[0].headers.authorization, "Bearer s3cret-value");
  assert.match(text(out), /^HTTP 200\n/);
  assert.match(text(out), /x-plain: fine/);
  assert.doesNotMatch(text(out), /s3cret-value|set-cookie/);
  await httpCommand(["http", "https://cdn.example.net/file"], "", s, doFetch);
  assert.equal(asked[1].headers.authorization, undefined);
});

test("a guest cannot set the headers of the connection", async () => {
  const { asked, doFetch } = net({});
  for (const header of ["Host: evil.example", "Content-Length: 1", "CF-Connecting-IP: 1.1.1.1", "X-Forwarded-For: 1.1.1.1", "bad header: x", "X-A: a\r\nX-B: b"]) {
    const [code] = await httpCommand(["http", "https://api.example.com/", "-H", header], "", state(), doFetch);
    assert.equal(code, 2, header);
  }
  assert.equal(asked.length, 0);
});

test("a redirect is followed to an allowed host only, and a change is not sent on", async () => {
  const moved = (to) => new Response(null, { status: 302, headers: { location: to } });
  const { asked, doFetch } = net({
    "https://api.example.com/a": moved("/b"),
    "https://api.example.com/b": moved("https://cdn.example.net/c"),
    "https://cdn.example.net/c": json({ at: "c" }),
    "https://api.example.com/out": moved("https://evil.example.org/"),
    "https://api.example.com/in": moved("https://127.0.0.1/admin"),
    "https://api.example.com/loop": moved("/loop"),
    "https://api.example.com/odd": moved("https://["),
  });
  const secrets = { "api.example.com": { authorization: "Bearer k" } };
  const s = () => state({ hosts: ["api.example.com", "cdn.example.net"], secrets, allowWrites: true });
  const [code, out] = await httpCommand(["http", "https://api.example.com/a"], "", s(), doFetch);
  assert.deepEqual([code, text(out)], [0, '{"at":"c"}']);
  // The caller's header did not follow to the other host.
  assert.deepEqual(asked.map((a) => a.headers.authorization), ["Bearer k", "Bearer k", undefined]);
  for (const [path, why] of [["out", /redirected to what is not allowed/], ["in", /redirected to what is not allowed/], ["loop", /more than 5 redirects/], ["odd", /redirected to what is not an address/]]) {
    const [c, , err] = await httpCommand(["http", `https://api.example.com/${path}`], "", s(), doFetch);
    assert.equal(c, 1);
    assert.match(err, why);
  }
  const [c, , err] = await httpCommand(["http", "post", "https://api.example.com/a", "-d", "x"], "", s(), doFetch);
  assert.equal(c, 1);
  assert.match(err, /POST was redirected/);
});

test("an answer over the limit is refused, and a command has a number of requests", async () => {
  const { doFetch } = net({
    "https://api.example.com/big": () => new Response(new Uint8Array(MAX_RESPONSE_BYTES + 1)),
    "https://api.example.com/fits": () => new Response(new Uint8Array(MAX_RESPONSE_BYTES)),
    "https://api.example.com/": () => json(1),
  });
  const [code, out, err] = await httpCommand(["http", "https://api.example.com/big"], "", state(), doFetch);
  assert.deepEqual([code, out], [1, ""]);
  assert.match(err, /more than 8 MiB/);
  const [ok, all] = await httpCommand(["http", "https://api.example.com/fits"], "", state(), doFetch);
  assert.deepEqual([ok, all.length], [0, MAX_RESPONSE_BYTES]);

  const one = state();
  for (let i = 0; i < MAX_REQUESTS; i++) {
    assert.equal((await httpCommand(["http", "https://api.example.com/"], "", one, doFetch))[0], 0);
  }
  const [last, , why] = await httpCommand(["http", "https://api.example.com/"], "", one, doFetch);
  assert.equal(last, 1);
  assert.match(why, /at most 32 requests/);
});

test("a place that cannot be reached is a failed command, not an exception", async () => {
  const { doFetch } = net({});
  const [code, , err] = await httpCommand(["http", "https://api.example.com/"], "", state(), doFetch);
  assert.deepEqual([code, err], [1, "http: api.example.com: no such place\n"]);
  assert.equal((await httpCommand(["http"], "", state(), doFetch))[0], 2);
  assert.equal((await httpCommand(["http", "--help"], "", state(), doFetch))[0], 0);
  assert.equal((await httpCommand(["http", "https://api.example.com/", "--verbose"], "", state(), doFetch))[0], 2);
});
