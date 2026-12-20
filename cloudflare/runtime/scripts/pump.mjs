// Two things of a shard that the pump runs in a Durable Object
// (specification §9.5, docs/ravm/platform.md §13):
//
// - How long a request to one actor waits while another actor of the
//   shard is busy: requests to the durable counter, with nothing else
//   runnable and then beside an actor that never ends its turn. For
//   each, how many slices the shard ran before it was answered.
// - That nothing leaves for a transaction that was lost: the object is
//   ended at every write and commit of a request that adds one to the
//   counter, and just after each commit. An answer that was seen must
//   be in the store that the next instance finds.
//
//   RUNTIME_URL=… RUNTIME_TOKEN=… npm run pump -- [busy] [lost] [--save[=AS]]
//
// Without `busy` or `lost`, both.
import { about, ask, bytes, keep, saving, shard as named, transcript } from "./door.mjs";

const given = process.argv.slice(2);
const as = saving(given, "pump");
const parts = ["busy", "lost"].filter((part) => given.includes(part));
const doing = (part) => parts.length === 0 || parts.includes(part);

const inputs = transcript("pump");

/** Loads the modules and opens the shard: every life of an object
 *  needs it, until the object activates itself. */
async function activate(shard) {
  for (const module of inputs.load) await ask(`${shard}/call/load`, bytes(module));
  const opened = await ask(`${shard}/call/open`, bytes(inputs.open));
  if (opened.result < 0) throw new Error(`open was refused: ${opened.result}`);
}

/** Spawns an actor from outside, and fails if the shard refused it. */
async function spawn(shard, input) {
  const spawned = await ask(`${shard}/give/spawn`, bytes(input));
  if (spawned.result < 0) throw new Error(`a spawn was refused: ${spawned.result}`);
}

/** A request, timed from here. */
async function request(shard, input) {
  const began = performance.now();
  const answer = await ask(`${shard}/request`, bytes(input));
  return { ...answer, client_ms: performance.now() - began };
}

/** The count that the store of a shard holds, after its object was
 *  ended or not: asked of the next instance, which is activated if the
 *  shard is not open. An object that is still ending fails a call, and
 *  is asked again. */
async function found(shard) {
  for (let tries = 1; ; tries += 1) {
    try {
      const status = await ask(`${shard}/call/status`);
      if (status.result < 0) await activate(shard);
      return (await request(shard, inputs.ask)).reason;
    } catch (error) {
      if (tries === 10) throw error;
      await new Promise((done) => setTimeout(done, 50));
    }
  }
}

const middle = (numbers) => numbers.toSorted((a, b) => a - b)[numbers.length >> 1];

function summed(answers) {
  return {
    requests: answers.length,
    slices_most: Math.max(...answers.map((answer) => answer.slices)),
    slices_median: middle(answers.map((answer) => answer.slices)),
    ms_in_the_object_median: middle(answers.map((answer) => answer.ms)),
    ms_in_the_object_most: Math.max(...answers.map((answer) => answer.ms)),
    ms_at_the_client_median: Math.round(middle(answers.map((answer) => answer.client_ms)) * 10) / 10,
  };
}

const result = await about();
let wrong = 0;

if (doing("busy")) {
  const shard = named("busy");
  try {
    await activate(shard);
    await spawn(shard, inputs.counter);
    // An object that computes is moved to another isolate once, early
    // in its life (platform.md §6.4): the request that meets the move
    // fails or is refused, the shard is activated again from its store,
    // and what was volatile, the busy actor, is spawned again.
    let moves = 0;
    const asks = async (count, beside) => {
      const answers = [];
      if (beside !== undefined) await spawn(shard, beside);
      while (answers.length < count) {
        let answer;
        try {
          answer = await request(shard, inputs.ask);
        } catch {
          answer = undefined;
        }
        if (answer?.result === 0) {
          answers.push(answer);
          continue;
        }
        moves += 1;
        if (moves > 3) throw new Error("the object lost its shard more than three times");
        await found(shard);
        if (beside !== undefined) await spawn(shard, beside);
      }
      return answers;
    };
    const alone = await asks(30);
    const beside = await asks(30, inputs.spinner);
    result.busy = { alone: summed(alone), beside_a_busy_actor: summed(beside), shard_lost_meanwhile: moves };
    // The same answer every time: the count, which nothing changed.
    if (new Set([...alone, ...beside].map((answer) => `${answer.how} ${answer.reason}`)).size !== 1) wrong += 1;
  } finally {
    await ask(`${shard}/clear`);
  }
  console.log(JSON.stringify(result.busy, null, 2));
}

if (doing("lost")) {
  // What the answers are, from a shard that nothing is done to: the
  // count after one request that adds one, after two, and asked for.
  const counts = [];
  {
    const shard = named("counts");
    try {
      await activate(shard);
      await spawn(shard, inputs.counter);
      for (const input of [inputs.bump, inputs.bump, inputs.ask]) counts.push((await request(shard, input)).reason);
    } finally {
      await ask(`${shard}/clear`);
    }
  }
  if (counts[0] === counts[1] || counts[1] !== counts[2]) throw new Error(`the counter does not count: ${counts}`);

  // `places` are the steps the request was ended at; `through` is the
  // fuse that it outlasted, which ends the sweep.
  const lost = { places: 0, lost_with_its_commit: 0, lost_without: 0, an_answer_without_its_commit: 0, through: null };
  for (let writes = 0; lost.through === null; writes += 1) {
    if (writes > 64) throw new Error("the request outlasts no fuse");
    const shard = named(`lost-${writes}`);
    try {
      await activate(shard);
      await spawn(shard, inputs.counter);
      await request(shard, inputs.bump);
      await ask(`${shard}/fuse?writes=${writes}&cut`);
      // The request that is cut off: it is answered, or it fails.
      let answer;
      try {
        answer = await request(shard, inputs.bump);
      } catch {
        answer = undefined;
      }
      // What the next instance finds.
      const stored = await found(shard);
      if (stored !== counts[0] && stored !== counts[1]) {
        throw new Error(`cut at ${writes}: the counter is at neither count: ${stored}`);
      }
      // An answer with what it tells in the store: the object was not
      // ended before the request was through, so every place was tried.
      if (answer !== undefined && answer.reason === counts[1] && stored === counts[1]) {
        lost.through = writes;
        continue;
      }
      lost.places += 1;
      if (answer !== undefined) lost.an_answer_without_its_commit += 1;
      else if (stored === counts[1]) lost.lost_with_its_commit += 1;
      else lost.lost_without += 1;
    } finally {
      await ask(`${shard}/clear`);
    }
  }
  result.lost = lost;
  wrong += lost.an_answer_without_its_commit;
  console.log(JSON.stringify(lost, null, 2));
}

await keep(as, result);
if (wrong > 0) process.exit(1);
