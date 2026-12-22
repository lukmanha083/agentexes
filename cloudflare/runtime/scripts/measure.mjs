// What a shard holds and costs in a Durable Object (issue #134,
// docs/ravm/platform.md §22, docs/ravm/calibration.md §12): the
// workloads of `ravm-core`'s `benches/workloads/durable.rs` and the
// actor examples, run in objects of their own by `POST
// /shard/NAME/measure`, which makes steps of the boundary once and then
// others many times, and says what they wrote and left.
//
// The clock of an object stands still while it computes, so the time is
// taken here: a call with its rounds, less the same call with none. Each
// is made [`TIMES`] times, in an object of its own, and the least is
// kept: what is added to it is the network's.
//
//   turns     a message and its turn, committed alone: for each state an
//             actor holds, durable and volatile; and a hundred turns in
//             one commit
//   messages  actors that send among themselves, with no input between
//   bytes     what an actor of each kind takes in memory and in the store
//   actors    how many a shard takes: in memory until it refuses, and
//             durable ones that wait, by the hundred thousand
//   mailbox   a mailbox filled to its limits, and emptied
//
//   RUNTIME_URL=… RUNTIME_TOKEN=… npm run measure -- [PART…] [--save[=AS]]
//
// Without a part, all. It is no part of the remote suite: it measures,
// and holds only that every step was taken.
import { about, ask, keep, saving, shard as named, transcript } from "./door.mjs";

const given = process.argv.slice(2);
const as = saving(given, "measure");
const PARTS = ["turns", "messages", "bytes", "actors", "mailbox"];
const parts = given.filter((word) => !word.startsWith("--"));
const unknown = parts.filter((part) => !PARTS.includes(part));
if (unknown.length > 0) {
  console.error(`no part ${unknown.join(", ")}: the parts are ${PARTS.join(", ")}`);
  process.exit(2);
}
const doing = (part) => parts.length === 0 || parts.includes(part);

const inputs = transcript("measure");
/** How often a measurement is made, the least time being kept. */
const TIMES = 5;
/** The least time a measurement must take to be one: the network's part
 *  of two calls differs by more than a few milliseconds. */
const LEAST_MS = 50;
/** The results of the boundary that end a round (contract 07 §3.7). */
const SYSTEM_LIMIT = -5;
const MAILBOX_FULL = -7;

const wrong = [];
const round1 = (value) => Math.round(value * 10) / 10;
const mib = (bytes) => round1(bytes / (1 << 20));

/** The steps that every measurement begins with: the modules loaded and
 *  the shard opened, with room for a million actors if `wide`. */
const opening = (wide = false) => [
  ...inputs.load.map((input) => ({ call: "load", input })),
  { call: "open", input: wide ? inputs.open_wide : inputs.open },
];

/** One call of `measure` at `shard`: what it gave, and how long it took
 *  here, in milliseconds. */
async function once(shard, setup, round, rounds, stored = false) {
  const began = performance.now();
  const measured = await ask(`${shard}/measure`, JSON.stringify({ setup, round, rounds, stored }));
  return { ...measured, ms: performance.now() - began };
}

/** A measurement: `rounds` of `round` after `setup`, in objects of their
 *  own. The rows are counted in a call of their own, which is not
 *  timed. Gives the last answer with `ms`, the least time the rounds took
 *  over the same call without them, and `each_us`, that for a round. A
 *  call that fails (the network, or an object that was moved while it
 *  computed, `platform.md` §6.4) is made again. `expect` is the result
 *  that may end the rounds early. */
async function measure(what, setup, round, rounds, expect) {
  const least = { with: Infinity, without: Infinity };
  let last;
  for (let time = 0, failures = 0; time < TIMES; ) {
    const shard = named("measure");
    try {
      // A first call makes the object, which takes its own time: the two
      // that are held against each other find it made.
      await once(shard, setup, round, 0);
      await ask(`${shard}/clear`);
      const without = await once(shard, setup, round, 0);
      await ask(`${shard}/clear`);
      const made = await once(shard, setup, round, rounds);
      if (made.error !== undefined) throw new Error(made.error);
      least.with = Math.min(least.with, made.ms);
      least.without = Math.min(least.without, without.ms);
      // The rows as the rounds left them: a call with no step of its own.
      const { stored_rows, stored_bytes } = await once(shard, [], [], 0, true);
      last = { ...made, stored_rows, stored_bytes };
      time += 1;
    } catch (error) {
      failures += 1;
      if (failures > 3) {
        wrong.push(`${what}: ${error.brief ?? error.message}`);
        return null;
      }
    } finally {
      await ask(`${shard}/clear`).catch(() => {});
    }
  }
  if (last.setup.some(({ result }) => result < 0)) wrong.push(`${what}: a step of the setup was refused`);
  if (last.refused !== undefined ? last.refused.result !== expect : expect !== undefined || last.rounds !== rounds) {
    wrong.push(`${what}: ${last.rounds} rounds of ${rounds}${last.refused ? `, refused with ${last.refused.result}` : ""}`);
  }
  const ms = Math.max(0, least.with - least.without);
  // A time too short to be told from the network's is none.
  const timed = ms >= LEAST_MS && last.rounds > 0;
  return { ...last, ms: timed ? round1(ms) : null, each_us: timed ? Math.round((ms * 10_000) / last.rounds) / 10 : null };
}

/** What a result says of a measurement: the counts, without the setup. */
function said(measured, more = {}) {
  if (measured === null) return { failed: true };
  const { rounds, ms, each_us, rows_written, rows_read, commits, actors, in_memory, held, memory_bytes, database_bytes, stored_rows, stored_bytes } = measured;
  return { rounds, ms, each_us, rows_written, rows_read, commits, actors, in_memory, held, memory_bytes, database_bytes, stored_rows, stored_bytes, ...more };
}

const result = await about();

if (doing("turns")) {
  // A message from outside and its turn, committed before the next: the
  // workload of `calibration.md` §11, here over the object's database.
  // As many as take some third of a second: the network's part of a
  // call differs by milliseconds from one to the next.
  const ROUNDS = { volatile: [200_000, 200_000, 200_000, 200_000], durable: [20_000, 3_000, 600, 2_500] };
  result.turns = [];
  for (const [nth, holder] of inputs.holders.entries()) {
    const line = { holds: holder.holds };
    for (const kind of ["volatile", "durable"]) {
      const setup = [...opening(), { call: "spawn", input: holder[kind] }, { call: "settle" }];
      const spawned = setup.length - 2;
      const measured = await measure(`a ${kind} turn, the actor holds ${holder.holds}`, setup, [{ call: "send", input: inputs.message, from: spawned }, { call: "settle" }], ROUNDS[kind][nth]);
      line[kind] = said(measured, measured && {
        turn_us: measured.each_us,
        turns_a_second: measured.each_us && Math.round(1e6 / measured.each_us),
        rows_written_a_turn: round1(measured.rows_written / measured.rounds),
        rows_read_a_turn: round1(measured.rows_read / measured.rounds),
      });
    }
    result.turns.push(line);
    console.error(`turns: ${holder.holds}: volatile ${line.volatile.turn_us} µs, durable ${line.durable.turn_us} µs, ${line.durable.rows_written_a_turn} rows`);
  }
  // A hundred messages given, and then their turns in one commit.
  const [small] = inputs.holders;
  const setup = [...opening(), { call: "spawn", input: small.durable }, { call: "settle" }];
  const many = await measure("a hundred durable turns in a commit", setup, [{ call: "send", input: inputs.message, from: setup.length - 2 }, { call: "settle", every: 100 }], 200_000);
  result.turns_in_one_commit = said(many, many && {
    turn_us: many.each_us,
    turns_a_second: many.each_us && Math.round(1e6 / many.each_us),
    rows_written_a_turn: Math.round((many.rows_written / many.rounds) * 1000) / 1000,
  });
  console.error(`turns: a hundred in a commit: ${many?.each_us} µs each`);
}

if (doing("messages")) {
  // Actors that send among themselves: a ping that calls a pong 100,000
  // times, which is 200,000 messages and as many turns, and a parent
  // with 10,000 workers. Volatile, in one call of the shard after the other.
  const of = async (what, spawn, messages, rounds) => {
    const measured = await measure(what, opening(), [{ call: "spawn", input: spawn }, { call: "settle" }], rounds);
    if (measured && measured.actors !== 0) wrong.push(`${what}: ${measured.actors} actors are left`);
    const all = messages * rounds;
    const timed = measured?.ms != null;
    return said(measured, measured && { messages: all, message_us: timed ? Math.round((measured.ms * 1e5) / all) / 100 : null, messages_a_second: timed ? Math.round(all / (measured.ms / 1000)) : null });
  };
  result.messages = {
    ping_pong: await of("ping and pong", inputs.ping, 200_001, 1),
    // Ten parents, one after the other.
    fan_out: await of("a parent and 10,000 workers", inputs.fan_out, 10_000, 10),
  };
  console.error(`messages: ping and pong ${result.messages.ping_pong.messages_a_second} a second`);
}

if (doing("bytes")) {
  // What an actor takes: four hundred of each kind, in memory by what
  // the shard counts of them, and in the store by their rows. The Wasm
  // memory grows by pages of 64 KiB and the database by pages of 4 KiB,
  // so of an actor that holds little they say little here: `actors` has
  // its memory of 16,384, and its database of 500,000.
  const COUNT = 400;
  result.bytes = [];
  const empty = await measure("no actor", opening(), [], 0);
  for (const holder of inputs.holders) {
    const line = { holds: holder.holds };
    for (const kind of ["volatile", "durable"]) {
      const measured = await measure(`${COUNT} ${kind} actors that hold ${holder.holds}`, opening(), [{ call: "spawn", input: holder[kind] }, { call: "settle" }], COUNT);
      line[kind] = measured && empty
        ? {
            held_bytes: Math.round(measured.held / COUNT),
            memory_bytes: Math.round((measured.memory_bytes - empty.memory_bytes) / COUNT),
            stored_rows: (measured.stored_rows - empty.stored_rows) / COUNT,
            stored_bytes: Math.round((measured.stored_bytes - empty.stored_bytes) / COUNT),
            database_bytes: Math.round((measured.database_bytes - empty.database_bytes) / COUNT),
          }
        : { failed: true };
    }
    result.bytes.push(line);
    console.error(`bytes: ${holder.holds}: ${line.durable.held_bytes} held, ${line.durable.stored_bytes} stored`);
  }
}

if (doing("actors")) {
  const [small] = inputs.holders;
  const spawning = (kind) => [{ call: "spawn", input: small[kind] }, { call: "settle", every: 256 }];
  // In memory: volatile actors that hold nothing, until the shard
  // refuses one: by its count of actors, and with room for a million by
  // its budget.
  // The memory of a shard with no actor is not theirs.
  const none = await measure("no actor", opening(), [], 0);
  const each = (measured) =>
    measured && none && measured.rounds > 0 && {
      held_bytes_each: Math.round(measured.held / measured.rounds),
      memory_bytes_each: Math.round((measured.memory_bytes - none.memory_bytes) / measured.rounds),
    };
  const counted = await measure("volatile actors until the count refuses", opening(), spawning("volatile"), 100_000, SYSTEM_LIMIT);
  // With room for a million the budget would refuse, at a memory no
  // isolate has (`platform.md` §22): 60,000 are what one takes safely.
  const wide = await measure("60,000 volatile actors", opening(true), spawning("volatile"), 60_000);
  result.actors = { in_memory_by_count: said(counted, each(counted)), in_memory_wide: said(wide, each(wide)) };
  console.error(`actors: ${counted?.rounds} by the count (${mib(counted?.memory_bytes ?? 0)} MiB of memory); ${wide?.rounds} take ${mib(wide?.held ?? 0)} MiB held and ${mib(wide?.memory_bytes ?? 0)} MiB of memory`);

  // Durable ones that wait: 20,000 in each call, in one object, which
  // is activated over those before them each time. None is refused by
  // the budget, which does not count an actor that is as it was stored.
  const EACH = 20_000;
  const CALLS = 25;
  const shard = named("measure");
  result.actors.waiting = [];
  try {
    // One that waits from the first: a message to it later finds it in
    // the store, among however many.
    const begun = await once(shard, [...opening(true), { call: "spawn", input: small.durable }, { call: "settle" }, { call: "persist" }], [], 0);
    const first = begun.setup.at(-3)?.output;
    if (first === undefined) throw new Error("the first actor was not spawned");
    for (let call = 1; call <= CALLS; call += 1) {
      let filled;
      for (let tries = 0; filled === undefined && tries < 3; tries += 1) {
        // A call that failed may have stored some: the count is read.
        filled = await once(shard, opening(true), spawning("durable"), EACH).catch(() => undefined);
      }
      if (filled === undefined || filled.error !== undefined || filled.refused !== undefined) {
        wrong.push(`durable actors that wait: the call ${call} ${filled?.error ?? (filled?.refused ? `was refused with ${filled.refused.result}` : "failed")}`);
        break;
      }
      // What a life over them begins with, and a message to one of them.
      // The opening is the round, with a run until the shard has
      // recovered, so that what it reads is counted, and the time is
      // held against a call that only loads the modules.
      const loads = opening(true).slice(0, -1);
      let activated = Infinity;
      let recovery;
      for (let time = 0; time < TIMES; time += 1) {
        const without = await once(shard, loads, [], 0);
        recovery = await once(shard, loads, [...opening(true).slice(-1), { call: "settle" }], 1);
        if (recovery.error !== undefined || recovery.rounds !== 1) wrong.push(`durable actors that wait: the activation over ${filled.actors} ${recovery.error ?? "was refused"}`);
        activated = Math.min(activated, Math.max(0, recovery.ms - without.ms));
      }
      const { database_bytes, stored_rows, stored_bytes } = await once(shard, [], [], 0, true);
      const wake = await once(shard, opening(true), [{ call: "send", input: first + inputs.message }, { call: "settle" }], 1);
      if (wake.error !== undefined || wake.rounds !== 1 || wake.setup.some(({ result }) => result < 0)) {
        wrong.push(`durable actors that wait: the message to the first of ${filled.actors} ${wake.error ?? `was refused${wake.refused ? ` with ${wake.refused.result}` : ""}`}`);
      }
      result.actors.waiting.push({
        actors: filled.actors,
        fill_ms: round1(filled.ms),
        in_memory: filled.in_memory,
        held: filled.held,
        memory_bytes: filled.memory_bytes,
        database_bytes,
        stored_rows,
        stored_bytes,
        // A time too short to be told from the network's is none.
        activation_ms: activated >= LEAST_MS ? round1(activated) : null,
        activation_rows_read: recovery.rows_read,
        wake_refused: wake.refused?.result ?? null,
        wake_rows_read: wake.rows_read,
        wake_rows_written: wake.rows_written,
      });
      console.error(`actors: ${filled.actors} wait: filled in ${round1(filled.ms)} ms, activation ${activated >= LEAST_MS ? `${round1(activated)} ms` : `under ${LEAST_MS} ms`}, ${mib(database_bytes)} MiB stored`);
    }
  } catch (error) {
    wrong.push(`durable actors that wait: ${error.brief ?? error.message}`);
  } finally {
    await ask(`${shard}/clear`).catch(() => {});
  }
}

if (doing("mailbox")) {
  // A mailbox filled to its limits (contract 05 §3.5) with no turn
  // between, and so with no commit: the messages are in the open
  // transaction, of a durable actor too. By messages, and by bytes with
  // messages of 64 KiB; and the
  // 10,000 taken in one run, five times.
  const [small] = inputs.holders;
  result.mailbox = {};
  for (const kind of ["volatile", "durable"]) {
    const setup = [...opening(), { call: "spawn", input: small[kind] }, { call: "settle" }];
    const from = setup.length - 2;
    const filled = await measure(`a ${kind} mailbox filled by messages`, setup, [{ call: "send", input: inputs.message, from }], 20_000, MAILBOX_FULL);
    const large = await measure(`a ${kind} mailbox filled by bytes`, setup, [{ call: "send", input: inputs.large, from }], 1_000, MAILBOX_FULL);
    const fill = Array.from({ length: 10 }, () => ({ call: "send", input: inputs.message, from }));
    const taken = await measure(`a ${kind} mailbox of 10,000 taken`, setup, [...fill, { call: "settle", every: 1000 }], 5_000);
    result.mailbox[kind] = {
      by_messages: said(filled, filled && { send_us: filled.each_us }),
      by_bytes: said(large, large && { send_us: large.each_us }),
      filled_and_taken: said(taken, taken && { rows_read_a_message: Math.round(taken.rows_read / taken.rounds / 10 * 100) / 100, message_us: taken.each_us && Math.round(taken.each_us * 10) / 100, rows_written_a_message: Math.round(taken.rows_written / taken.rounds / 10 * 100) / 100 }),
    };
    console.error(`mailbox: ${kind}: full at ${filled?.rounds} messages (${mib(filled?.held ?? 0)} MiB held) and at ${large?.rounds} of 64 KiB (${mib(large?.held ?? 0)} MiB)`);
  }
}

result.wrong = wrong;
console.log(JSON.stringify(result, null, 2));
await keep(as, result);
if (wrong.length > 0) {
  console.error(wrong.join("\n"));
  process.exit(1);
}
