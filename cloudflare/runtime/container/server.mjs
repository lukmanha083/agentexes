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
//
// A POST that carries `Idempotency-Key` is answered with what its first
// one was: the key is held from the start of the request, so that one
// which comes again while the first is at work waits for it.

import { createServer } from "node:http";
import { randomUUID } from "node:crypto";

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
