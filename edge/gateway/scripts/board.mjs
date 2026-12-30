// The gateway for a board on the same network, and what became of its
// readings (docs/edge/device-link.md §6): `npm run board -- ADDRESS:PORT
// CERTIFICATE KEY DEVICE PUBLIC_KEY MINUTES [--lose]`. The gateway itself is
// heard on this computer only; the board speaks to a door in front of it
// that takes a sync and nothing else, over HTTPS. With `--lose` the door
// loses requests and answers, gives wrong ones, and is shut for three
// minutes after ten.

import { readFileSync } from "node:fs";
import { createServer } from "node:https";
import { decode, encode } from "../test/device.mjs";
import { gateway } from "./local.mjs";

const [address, certificate, privateKey, id, publicKey, minutes, lose] = process.argv.slice(2);
const [host, port] = address.split(":");
const other = await crypto.subtle.generateKey("Ed25519", true, ["sign"]);
const local = await gateway(8793);

/** What each batch that arrived says, by channel and time. */
const sent = new Map();
const count = { syncs: 0, answered: 0, again: 0, restarts: 0, bytes: 0 };
const wrongs = [];
/** The messages that were not acknowledged to the board, and its last ctr. */
let [open, last] = [[], null];
let old = null;

/** Notes a request; its readings only if it `arrives` at the gateway. */
function note(request, arrives) {
  const { ctr, up } = decode(decode(request)[2]);
  if (last !== null && ctr <= last) wrongs.push(`ctr ${ctr} after ${last}`);
  // It goes on at the next block after a restart, and by one otherwise.
  if (last !== null && ctr !== last + 1) {
    count.restarts += 1;
    open = [];
  }
  last = ctr;
  const seqs = up.map(([seq]) => seq);
  if (open.some((seq, at) => seqs[at] !== seq)) wrongs.push(`messages ${open} are gone, there are ${seqs}`);
  if (open.length > 0) count.again += 1;
  open = seqs;
  if (!arrives) return;
  for (const [, , payload] of up) {
    const { t, n, dt = 0, s } = decode(payload);
    for (const { c, e = 0, d } of s) {
      if (!sent.has(c)) sent.set(c, new Map());
      let [at, sum] = [t, 0];
      for (let row = 0; row < n; row += 1) {
        if (row > 0) at += typeof dt === "number" ? dt : dt[row - 1];
        sum += d[row];
        const value = sum / 10 ** e;
        if ((sent.get(c).get(at) ?? value) !== value) wrongs.push(`channel ${c} has two values at ${at}`);
        sent.get(c).set(at, value);
      }
    }
  }
}

async function forged(answer) {
  const [first, , payload] = decode(answer);
  const signed = encode(["Signature1", first, new Uint8Array(), payload]);
  const signature = new Uint8Array(await crypto.subtle.sign("Ed25519", other.privateKey, signed));
  return encode([first, {}, payload, signature]);
}

const troubles = ["request lost", "answer lost", "answer changed", "answer to another", "other key"];
for (const trouble of troubles) count[trouble] = 0;

async function sync(request, response) {
  if (request.method !== "POST" || request.url !== "/v1/link") return response.writeHead(404).end();
  const parts = [];
  for await (const part of request) parts.push(part);
  const body = new Uint8Array(Buffer.concat(parts));
  count.syncs += 1;
  count.bytes += body.length;
  const trouble = lose && Math.random() < 0.4 ? troubles[Math.floor(Math.random() * troubles.length)] : null;
  if (trouble) count[trouble] += 1;
  note(body, trouble !== "request lost");
  if (trouble === "request lost") return request.socket.destroy();
  const got = await fetch(`${local.base}/v1/link`, { method: "POST", body });
  if (!got.ok) {
    wrongs.push(`the gateway answers ${got.status}`);
    return response.writeHead(got.status).end();
  }
  let answer = new Uint8Array(await got.arrayBuffer());
  const right = answer;
  if (trouble === "answer lost") return request.socket.destroy();
  if (trouble === "answer changed") {
    answer = answer.slice();
    answer[Math.floor(Math.random() * answer.length)] ^= 1 << Math.floor(Math.random() * 8);
  } else if (trouble === "answer to another" && old) answer = old;
  else if (trouble === "other key") answer = await forged(answer);
  if (answer === right) {
    count.answered += 1;
    open = [];
  }
  old = right;
  response.writeHead(200, { "Content-Type": "application/cose", "Content-Length": answer.length }).end(answer);
}

try {
  const { source } = await local.register({ id, public_key: publicKey, site: "board", hint: "apac" });
  /** The syncs that are not over. */
  const under = new Set();
  const door = createServer({ cert: readFileSync(certificate), key: readFileSync(privateKey) }, (request, response) => {
    const work = sync(request, response)
      .catch((error) => {
        console.error(error);
        response.destroy();
      })
      .finally(() => under.delete(work));
    under.add(work);
  });
  door.on("tlsClientError", (error) => console.error(`TLS: ${error.message}`));
  // Such as a port that is taken, now or when the door opens again.
  const broken = new Promise((_, failed) => door.once("error", failed));
  await Promise.race([broken, new Promise((ready) => door.listen(Number(port), host, ready))]);
  console.log(`listening for ${minutes} minutes${lose ? ", with losses" : ""}`);
  const stop = new Promise((done) => process.once("SIGINT", done));
  const wait = (span) => new Promise((done) => setTimeout(done, span * 60_000).unref());
  const over = wait(minutes);
  const beat = setInterval(() => console.log(new Date().toISOString(), JSON.stringify(count), `${wrongs.length} wrong`), 60_000);
  if (lose) {
    wait(10).then(async () => {
      console.log("shut");
      door.close();
      door.closeAllConnections();
      await wait(3);
      door.listen(Number(port), host, () => console.log("open again"));
    });
  }
  await Promise.race([stop, over, broken]);
  clearInterval(beat);
  door.closeAllConnections();
  await new Promise((done) => door.close(done));
  // What they gave the gateway is stored before it is counted.
  await Promise.all(under);

  let readings = 0;
  for (const [channel, rows] of sent) {
    const stored = await local.readings("board", source, channel, 0, Date.now() + 86_400_000);
    readings += stored.length;
    const bad = stored.filter(([t, v]) => rows.get(t) !== v).length;
    if (stored.length !== rows.size || bad > 0) wrongs.push(`channel ${channel}: ${rows.size} sent, ${stored.length} stored, ${bad} of them other`);
  }
  // The third channel of each container numbers its rows from 0.
  for (const channel of [2, 12]) {
    const rows = [...(sent.get(channel) ?? [])].sort(([a], [b]) => a - b).map(([, row]) => row);
    const gaps = rows.flatMap((row, at) => (at > 0 && row !== rows[at - 1] + 1 ? [`${rows[at - 1]} to ${row}`] : []));
    console.log(`channel ${channel}: ${rows.length} rows from ${rows[0]} to ${rows.at(-1)}; gaps: ${gaps.join(", ") || "none"}`);
  }
  console.log(JSON.stringify(count));
  console.log(`${readings} readings stored.`);
  for (const wrong of wrongs.slice(0, 20)) console.log(`WRONG: ${wrong}`);
  const passed = wrongs.length === 0 && readings > 0;
  console.log(passed ? "PASSED" : "FAILED");
  if (!passed) process.exitCode = 1;
} finally {
  await local.stop();
}
