// The gateway (specification §10.7, docs/ravm/platform.md §18): a durable
// counter started from outside through the gateway, asked and counted up
// from outside, and found counting on after its shard was dropped from
// memory. Requests in a row are answered in their order. Refusals say what
// they are.
//
// Every name of the gateway is on shard "0" for now (the slot table), so
// this run opens that shard, with the counter loaded into it. A counter
// that a run left is stopped first.
//
//   RUNTIME_URL=… RUNTIME_TOKEN=… npm run gateway -- [--save[=AS]]
import { about, bytes, keep, saving, transcript } from "./door.mjs";

const as = saving(process.argv.slice(2), "gateway");
const inputs = transcript("memory");
const counter = bytes(inputs.load[0]);
const url = new URL(process.env.RUNTIME_URL);
const SHARD = "/shard/0";

/** One request to the gateway or the door: its status and its answer. */
async function call(path, json) {
  const response = await fetch(new URL(path, url), {
    method: "POST",
    headers: { Authorization: `Bearer ${process.env.RUNTIME_TOKEN}`, "Content-Type": "application/json" },
    body: typeof json === "string" ? json : JSON.stringify(json),
  });
  return { status: response.status, answer: await response.json() };
}

/** The count in the reason of an ask: {count, N}. */
const count = (reason) => reason?.tuple?.[1];

/** One call of the door with raw bytes, as the door takes them: its answer. */
async function raw(path, body) {
  const response = await fetch(new URL(path, url), {
    method: "POST",
    headers: { Authorization: `Bearer ${process.env.RUNTIME_TOKEN}` },
    body,
  });
  return response.json();
}

const wrong = [];
const expect = (holds, what) => holds || wrong.push(what);
const result = await about();

try {
  // The shard the gateway names is opened with the counter in it. A shard
  // that is open already answers `bad_state`, and one with the module
  // answers `bad_module`: both are what a run before this one left.
  const loaded = await raw(`${SHARD}/call/load`, counter);
  expect(loaded.result === 32 || loaded.result === -9, "the counter is loaded into the shard");
  const opened = await raw(`${SHARD}/call/open`, bytes(inputs.open));
  expect(opened.result >= 0 || opened.result === -2, "the shard opens");

  // A counter that an earlier run left is stopped.
  await call("/gateway/counter/send", { message: { atom: "stop" } });

  const started = await call("/gateway/counter/start", { module: "durable_counter", function: "start", durable: true });
  expect(started.status === 200 && typeof started.answer.pid === "string", "a durable counter is started from outside");
  result.start = { status: started.status };

  // Messages in a row to one actor, each one committed before the next:
  // the counter counts each `inc`, and an ask after each one says how many.
  const base = count((await call("/gateway/counter/request", { module: "durable_counter", function: "ask" })).answer.reason) ?? 0;
  const seen = [];
  for (let i = 1; i <= 5; i += 1) {
    const sent = await call("/gateway/counter/send", { message: { atom: "inc" } });
    expect(sent.status === 200 && sent.answer.sent === true, `inc ${i} is sent`);
    const asked = await call("/gateway/counter/request", { module: "durable_counter", function: "ask" });
    seen.push(count(asked.answer.reason));
  }
  expect(seen.every((value, at) => value === base + at + 1), `requests in a row are answered in their order: ${seen}`);
  result.in_order = { base, seen };

  // The object is dropped from memory: the next life counts on from what was stored.
  const ended = await raw(`${SHARD}/end`, "");
  expect("ended" in ended, "the object ends");
  // The shard may still be ending when the request comes: it is asked again then.
  let after = await call("/gateway/counter/request", { module: "durable_counter", function: "ask" });
  for (let tries = 1; tries < 10 && after.status !== 200; tries += 1) {
    await new Promise((done) => setTimeout(done, 200));
    after = await call("/gateway/counter/request", { module: "durable_counter", function: "ask" });
  }
  expect(count(after.answer.reason) === base + 5, "the counter goes on after its object was ended");
  result.after_end = { count: count(after.answer.reason) };

  // Refusals: what each one is, and that it changes nothing.
  const absent = await call("/gateway/nobody/send", { message: { atom: "inc" } });
  expect(absent.status === 404 && absent.answer.error === "no_actor", "a name nobody holds is refused as no_actor");
  const unknown = await call("/gateway/counter/start", { module: "no_such_module", function: "start" });
  expect(unknown.status === 404 && unknown.answer.error === "undef", "a module the shard does not have is refused");
  const badName = await call("/gateway/Counter/send", { message: { atom: "inc" } });
  expect(badName.status === 400, "a name that is not lower-case is refused");
  const notJson = await call("/gateway/counter/send", "not json");
  expect(notJson.status === 400, "a body that is not JSON is refused");
  const pid = await call("/gateway/counter/send", { message: { pid: { shard: 0, serial: "1" } } });
  expect(pid.status === 400 && pid.answer.error === "bad_term", "a message with a Pid is refused: a request holds none");
  const float = await call("/gateway/counter/start", { module: "durable_counter", function: "start", args: [1.5] });
  expect(float.status === 400, "a float has no form yet and is refused");
  const extra = await call("/gateway/counter/send", { message: { atom: "inc" }, what: 1 });
  expect(extra.status === 400, "a field the request does not have is refused");
  const large = await call("/gateway/counter/send", { message: "x".repeat((1 << 20) + 1) });
  expect(large.status === 413, "a request of more than 1 MiB is refused");
  const still = await call("/gateway/counter/request", { module: "durable_counter", function: "ask" });
  expect(count(still.answer.reason) === base + 5, "and the counter is as it was");

  result.refused = {
    absent: absent.status,
    unknown_module: unknown.status,
    bad_name: badName.status,
    not_json: notJson.status,
    pid: pid.status,
    float: float.status,
    extra_field: extra.status,
    too_large: large.status,
  };
  // The counter is stopped at the end, so the next run starts clean.
  await call("/gateway/counter/send", { message: { atom: "stop" } });
} catch (error) {
  wrong.push(String(error.message ?? error));
}

result.wrong = wrong;
console.log(JSON.stringify(result, null, 2));
await keep(as, result);
if (wrong.length > 0) process.exit(1);
