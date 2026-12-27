// The server of the test Container (Dockerfile). Nothing here lasts: what
// it counts and the keys it knows are in the memory of its process, and
// are gone when the instance sleeps (specification §12.3).
//
//   GET  /health         answered once the server listens
//   GET  /born           the identity of this process, and how long it runs
//   ANY  /echo           the method, the path, the headers and the body's length
//   GET  /count          how often /count and /wait were asked by POST
//   POST /count          counts, and answers with the count
//   POST /wait?ms=N      waits, then counts
//   GET  /slow?ms=N      waits, then answers as /born
//   POST /spin?ms=N      computes for N ms, then answers
//   GET  /big?n=N        N bytes
//   POST /exit           ends the process
//   POST /local?n=N      makes N bytes and reads them, here alone
//
// The files of the sandbox of the instance's name, asked of the host
// `sandbox.files`, which answers only an instance that was given them
// (contract 09 §4.6). KIND is `transfer` or `store`:
//
//   POST /make?kind=KIND&name=X&n=N   puts N bytes as X
//   POST /take?kind=KIND&name=X       reads X
//   POST /work?from=X&to=Y            reads the transfer X and puts its bytes as the transfer Y
//   POST /drop?kind=KIND&name=X       deletes X
//
// Each answers with the bytes, their CRC-32 and the milliseconds.
//
// A POST that carries `Idempotency-Key` is answered with what its first
// one was: the key is held from the start of the request, so that one
// which comes again while the first is at work waits for it.

import { createServer, request as outbound } from "node:http";
import { randomUUID } from "node:crypto";
import { crc32 } from "node:zlib";

const born = randomUUID();
const started = Date.now();
let count = 0;
/** What each key was answered, or the promise of it. */
const keys = new Map();

const wait = (ms) => new Promise((done) => setTimeout(done, ms));
const bounded = (value, most) => Math.min(Math.max(Number(value) || 0, 0), most);

async function bodyOf(request) {
  const parts = [];
  for await (const part of request) parts.push(part);
  return Buffer.concat(parts);
}

/** `n` bytes in pieces, which are never whole in memory. */
function* pieces(n) {
  for (let at = 0, piece = 0; at < n; at += 65536, piece += 1) yield Buffer.alloc(Math.min(65536, n - at), piece & 0xff);
}

/** A request of the files of the sandbox: `source` is the pieces of a
 *  body of `length` bytes, and `each` is given the pieces of the
 *  answer. What came of it: the status, the bytes of the answer, their
 *  CRC-32, and its text when it is no success. */
function files(method, path, { length, source, each } = {}) {
  return new Promise((done, failed) => {
    let answered = false;
    const asking = outbound({ host: "sandbox.files", port: 80, method, path, headers: length === undefined ? {} : { "content-length": length } }, (answer) => {
      answered = true;
      let [bytes, crc] = [0, 0];
      const said = [];
      answer.on("data", (piece) => {
        bytes += piece.length;
        crc = crc32(piece, crc);
        if (answer.statusCode !== 200) said.push(piece);
        else each?.(piece);
      });
      answer.on("end", () => done({ status: answer.statusCode, bytes, crc, ...(said.length > 0 ? { said: Buffer.concat(said).toString().slice(0, 300) } : {}) }));
      answer.on("error", failed);
    });
    // An answer that came before the body was sent whole is the answer.
    asking.on("error", (error) => answered || failed(error));
    // A host that does not answer is not waited for until the request ends.
    asking.setTimeout(30_000, () => asking.destroy(new Error("the files of the sandbox did not answer")));
    (async () => {
      for (const piece of source ?? []) {
        if (answered) break;
        if (!asking.write(piece)) await new Promise((drained) => asking.once("drain", drained));
      }
      asking.end();
    })().catch((error) => answered || failed(error));
  });
}

/** The path of a file: only a kind and a name the host knows are sent. */
function filed(url, name = url.searchParams.get("name"), kind = url.searchParams.get("kind") ?? "transfer") {
  if (kind !== "transfer" && kind !== "store") throw new Error("kind is transfer or store");
  return `/${kind}/${encodeURIComponent(name ?? "")}`;
}

async function answer(request, url, body) {
  const method = request.method;
  const ms = bounded(url.searchParams.get("ms"), 600_000);
  switch (`${method} ${url.pathname}`) {
    case "GET /health":
      return [200, "ok"];
    case "GET /born":
      return [200, { born, up_ms: Date.now() - started }];
    case "GET /slow":
      await wait(ms);
      return [200, { born, up_ms: Date.now() - started }];
    case "GET /count":
      return [200, { count, born }];
    case "POST /count":
      count += 1;
      return [200, { count, born }];
    case "POST /wait":
      await wait(ms);
      count += 1;
      return [200, { count, born, waited: ms }];
    case "POST /spin": {
      const until = Date.now() + ms;
      let turns = 0;
      while (Date.now() < until) turns += 1;
      return [200, { turns, born }];
    }
    case "GET /big":
      return [200, Buffer.alloc(bounded(url.searchParams.get("n"), 8 << 20), "x")];
    case "POST /local": {
      const from = Date.now();
      let [bytes, crc] = [0, 0];
      for (const piece of pieces(bounded(url.searchParams.get("n"), 128 << 20))) {
        bytes += piece.length;
        crc = crc32(piece, crc);
      }
      return [200, { bytes, crc, ms: Date.now() - from }];
    }
    case "POST /make": {
      const n = bounded(url.searchParams.get("n"), 128 << 20);
      const from = Date.now();
      let crc = 0;
      const source = (function* () {
        for (const piece of pieces(n)) {
          crc = crc32(piece, crc);
          yield piece;
        }
      })();
      const put = await files("PUT", filed(url), { length: n, source });
      return [put.status, { bytes: n, crc, ms: Date.now() - from, said: put.said }];
    }
    case "POST /take": {
      const from = Date.now();
      const got = await files("GET", filed(url));
      return [got.status, { ...got, ms: Date.now() - from }];
    }
    case "POST /work": {
      // Of transfers alone: the file is whole in memory here.
      const from = Date.now();
      const held = [];
      const got = await files("GET", filed(url, url.searchParams.get("from"), "transfer"), { each: (piece) => held.push(piece) });
      if (got.status !== 200) return [got.status, got];
      const read_ms = Date.now() - from;
      const put = await files("PUT", filed(url, url.searchParams.get("to"), "transfer"), { length: got.bytes, source: held });
      return [put.status, { bytes: got.bytes, crc: got.crc, read_ms, ms: Date.now() - from, said: put.said }];
    }
    case "POST /drop": {
      const dropped = await files("DELETE", filed(url));
      return [dropped.status, { dropped: dropped.status === 200 }];
    }
    case "POST /exit":
      setTimeout(() => process.exit(0), 50);
      return [200, { exiting: true }];
    default:
      if (url.pathname === "/echo") {
        return [200, { method, path: request.url, headers: request.headers, length: body.length }];
      }
      return [404, { error: "no such path" }];
  }
}

/** The type and the bytes of an answer: bytes as they are, text, or JSON. */
function encoded(said) {
  if (Buffer.isBuffer(said)) return ["application/octet-stream", said];
  if (typeof said === "string") return ["text/plain", Buffer.from(said)];
  return ["application/json", Buffer.from(JSON.stringify(said))];
}

createServer(async (request, response) => {
  const url = new URL(request.url, "http://container");
  const key = request.method === "POST" ? request.headers["idempotency-key"] : undefined;
  let result;
  try {
    if (key !== undefined && keys.has(key)) result = await keys.get(key);
    else {
      const made = bodyOf(request).then((body) => answer(request, url, body));
      if (key !== undefined) keys.set(key, made);
      result = await made;
    }
  } catch (error) {
    result = [500, { error: String(error) }];
  }
  const [status, said] = result;
  const [type, bytes] = encoded(said);
  response.writeHead(status, { "content-type": type, "content-length": bytes.length });
  response.end(bytes);
}).listen(8080, "0.0.0.0");

// A rollout and a sleep say so first.
process.on("SIGTERM", () => process.exit(0));
