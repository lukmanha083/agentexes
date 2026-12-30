// The gateway (specification §10.7, docs/ravm/platform.md §18): a durable
// counter started from outside through the gateway, asked and counted up
// from outside, and found counting on after its shard was dropped from
// memory. Requests in a row are answered in their order. Refusals say what
// they are. A request is timed through the gateway and through the door.
//
// The name of the counter is on the shard its slot is on, by the slot
// table of the registry (specification §10.3). The
// deployment has opened it with the counter in it (`npm run bootstrap`,
// which a release runs): this run opens nothing. A counter that a run left
// is stopped first.
//
//   RUNTIME_URL=… RUNTIME_TOKEN=… npm run gateway -- [--save[=AS]]
import { about, bytes, homes, keep, reach, saving, transcript } from "./door.mjs";

const as = saving(process.argv.slice(2), "gateway");
const inputs = transcript("memory");
const url = new URL(process.env.RUNTIME_URL);
/** The shard of the counter's name. */
const SHARD = (await homes())("counter");

/** One request to the gateway or the door: its status and its answer. */
async function call(path, json) {
  const response = await reach(new URL(path, url), {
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
  const response = await reach(new URL(path, url), {
    method: "POST",
    headers: { Authorization: `Bearer ${process.env.RUNTIME_TOKEN}` },
    body,
  });
  return response.json();
}

/** How many times a request is timed each way. */
const ROUNDS = 50;

/** The least, the median and the ninth decile of `times`, in ms. */
function spread(times) {
  const sorted = [...times].sort((a, b) => a - b);
  const at = (part) => Number(sorted[Math.min(sorted.length - 1, Math.floor(part * sorted.length))].toFixed(1));
  return { least: at(0), median: at(0.5), p90: at(0.9) };
}

const wrong = [];
const expect = (holds, what) => holds || wrong.push(what);
const result = await about();

try {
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

  // Floats and maps in a request (contract 02 §10). The keys of the map are
  // of every type a request holds and come in no order: the shard takes
  // the document only if the gateway put them in the order of terms
  // (contract 01 §3). The atoms are ones the shard knows: a request holds
  // no other (contract 02 §5). The function returns, so no reason is given.
  const keys = [
    "ab", { bytes: "ff" }, "", [2], [1, 1], [1], [], { map: [[1, 0], [2, 0]] }, { map: [[2, 0]] }, { map: [[1, 3]] }, { map: [] },
    { tuple: [1, 2] }, { tuple: [{ atom: "stop" }] }, { tuple: [] }, { atom: "inc" }, { atom: "counter" }, { atom: "count" },
    { float: 1e300 }, { float: 9007199254740994 }, { integer: "9007199254740993" }, { float: 1.5 }, { float: 1 }, 1, -1, { float: -2.5 },
  ];
  const got = await call("/gateway/counter/request", {
    module: "maps",
    function: "get",
    args: [{ map: keys.map((key, at) => [key, at]) }, { float: 1 }],
  });
  expect(got.status === 200 && got.answer.how === 0, `a request with a float and a map in any order is run: ${got.status} ${got.answer.error ?? got.answer.how}`);
  result.terms = { status: got.status, how: got.answer.how, reason: got.answer.reason };

  // What the gateway costs: the same request, the actor that asks the
  // counter, through the gateway and through the door, in turns. The door
  // takes the input of the spawn as bytes and gives the reason as bytes;
  // the gateway makes the first from JSON and the second into it.
  const times = { gateway: [], door: [] };
  for (let round = 0; round < ROUNDS; round += 1) {
    let began = performance.now();
    const through = await call("/gateway/counter/request", { module: "durable_counter", function: "ask" });
    times.gateway.push(performance.now() - began);
    began = performance.now();
    const direct = await raw(`${SHARD}/request`, bytes(inputs.ask));
    times.door.push(performance.now() - began);
    expect(through.status === 200 && direct.result === 0, `round ${round}: both requests are answered`);
  }
  result.request_ms = { rounds: ROUNDS, gateway: spread(times.gateway), door: spread(times.door) };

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
  expect(float.status === 400 && float.answer.error === "bad_term", "a number that is not a safe integer is refused: a float is {float: N}");
  const twice = await call("/gateway/counter/send", { message: { map: [[1, 2], [1, 3]] } });
  expect(twice.status === 400 && twice.answer.error === "bad_term", "a map with a key twice is refused");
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
    key_twice: twice.status,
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
