import { BadParam, type Experiment, type Measured, type Params, type Step, one, said, whole } from "../experiment";
import { memory, object } from "./busy";

const NAME = "deploy";

/** One of the objects that are watched. They are known by the `name` the
 *  runs are given, so that several runs, and requests that follow one
 *  another, ask the same objects. */
function watched(env: Env, name: string, nth: number) {
  return env.LAB.get(env.LAB.idFromName(`deploy ${name} ${nth}`));
}

/** The name of the parameters: a word that makes no other object's name. */
function named(params: Params): string {
  const name = params.name ?? "";
  if (!/^[a-z0-9-]{1,32}$/.test(name)) throw new BadParam("name must be one of lower-case letters, digits and -");
  return name;
}

function ticks(state: DurableObjectState): SqlStorage {
  state.storage.sql.exec("CREATE TABLE IF NOT EXISTS ticks (n INTEGER PRIMARY KEY, version TEXT)");
  return state.storage.sql;
}

const steps: Record<string, Step> = {
  /** The version of the Worker that answers for this object, and what
   *  the object was built as. */
  async seen(state, _params, env) {
    return { seen: `${env.VERSION.id.slice(0, 8)} ${memory()}/${object(state)}` };
  },

  /** Ends the object: its memory is lost. */
  async end(state) {
    state.abort("on purpose");
    return {};
  },

  /** Ends each of the objects that are watched. */
  async end_all(_state, params, env) {
    for (let nth = 0; nth < Number(params.objects); nth += 1) {
      await watched(env, named(params), nth)
        .step(NAME, "end", {})
        .catch(() => {});
    }
    return {};
  },

  /** Asks each of the objects that are watched. */
  async look(_state, params, env) {
    const all: string[] = [];
    for (let nth = 0; nth < Number(params.objects); nth += 1) {
      all.push(
        await watched(env, named(params), nth)
          .step(NAME, "seen", {})
          .then(
            (found) => String(found.seen),
            (thrown) => `failed: ${said(thrown)}`,
          ),
      );
    }
    return { all: all.join(" | ") };
  },

  /** Has the first of the objects that are watched go on with one event
   *  for `seconds`, says what rows it wrote, and deletes them. */
  async go_on(_state, params, env) {
    const first = () => watched(env, named(params), 0);
    const began = Date.now();
    const ended = await first()
      .step(NAME, "linger", { seconds: params.seconds ?? "1", writes: params.writes ?? "always" })
      .then(
        (found) => `went on to its end${found.at_its_end === undefined ? "" : `, where ${found.at_its_end}`}`,
        (thrown) => `failed after ${Date.now() - began} ms: ${said(thrown)}`,
      );
    const ticked = (await first().step(NAME, "ticked", {})).ticked ?? null;
    await first().clear();
    return { ended, ticked };
  },

  /** One event that goes on for `seconds`: it writes a row every half
   *  second and waits. With `writes=at the end` it only waits, touches
   *  nothing of the store meanwhile, and writes one row when it is done:
   *  what it is in then, and whether the row was taken. */
  async linger(state, params, env): Promise<Measured> {
    const sql = ticks(state);
    const mine = env.VERSION.id.slice(0, 8);
    const at_the_end = params.writes === "at the end";
    const rounds = Number(params.seconds) * 2;
    for (let n = 0; n < rounds; n += 1) {
      if (!at_the_end) sql.exec("INSERT INTO ticks (version) VALUES (?)", mine);
      await scheduler.wait(500);
    }
    if (!at_the_end) return { rounds };
    const in_it = `it was ${mine} ${memory()}/${object(state)}`;
    try {
      sql.exec("INSERT INTO ticks (version) VALUES (?)", mine);
      await state.storage.sync();
      return { rounds, at_its_end: `${in_it}, and its row was taken` };
    } catch (thrown) {
      return { rounds, at_its_end: `${in_it}, and its row was refused: ${said(thrown)}` };
    }
  },

  /** The rows of `linger`: how many, and by which versions. */
  async ticked(state) {
    const rows = ticks(state).exec<{ version: string; count: number }>("SELECT version, count(*) AS count FROM ticks GROUP BY version ORDER BY min(n)").toArray();
    return { ticked: rows.map((row) => `${row.count} by ${row.version}`).join(", ") };
  },
};

/** Fact 10: how a deploy reaches objects that are alive. `objects`
 *  objects are known by a `name`, and the Worker is deployed anew, by
 *  hand, while they are asked which version answers for them and what
 *  they were built as.
 *
 *  `part=look` asks them once: asked for again and again
 *  (`scripts/repeat.mjs`), it is what requests that are new see.
 *  `part=end` has each end itself first.
 *  `part=watch` asks them every `every_ms` for `seconds` from one request,
 *  which began before the deploy, while one event of the first of them
 *  goes on all that time. */
export const deploy: Experiment = {
  fact: 10,
  about: "A deploy while objects are alive: when each has the new version, and what becomes of an event",
  steps,
  async drive(ask, params) {
    const part = one(params, "part", ["look", "end", "watch"]);
    const name = named(params);
    const objects = whole(params, "objects", 8, 16);
    const look = () => ask("look", { name, objects: String(objects) });
    if (part !== "watch") {
      // With `end`, each object is ended first, and built again by the
      // call that asks it.
      const measured: Measured = {};
      if (part === "end") await ask("end_all", { name, objects: String(objects) });
      for (const [nth, now] of String((await look()).all).split(" | ").entries()) measured[`object ${nth}`] = now;
      return measured;
    }
    const seconds = whole(params, "seconds", 150, 280);
    const every = whole(params, "every_ms", 500, 5_000);
    // With `writes=at the end`, the event that goes on touches nothing of
    // the store until it is done.
    const writes = one(params, "writes", ["always", "at the end"]);
    const measured: Measured = { part, seconds, every_ms: every, objects, the_event_writes: writes };
    const began = Date.now();
    const going_on = ask("go_on", { name, seconds: String(seconds), writes }).catch((thrown) => ({
      ended: `the object of the run failed after ${Date.now() - began} ms: ${said(thrown)}`,
      ticked: null,
    }));
    // What each object answered, written down whenever it is another
    // answer than the one before.
    const last: string[] = [];
    const told: string[][] = [];
    let polls = 0;
    // A poll that fails says nothing of any object: it is written down
    // apart from them.
    const failed: string[] = [];
    while (Date.now() - began < seconds * 1_000) {
      const at = Date.now() - began;
      const all = await look().then(
        (found) => String(found.all).split(" | "),
        (thrown) => {
          failed.push(`${said(thrown)} at ${at} ms`);
          return [];
        },
      );
      polls += 1;
      for (const [nth, now] of all.entries()) {
        if (last[nth] !== now) (told[nth] ??= []).push(`${now} at ${at} ms`);
        last[nth] = now;
      }
      await scheduler.wait(every);
    }
    measured.polls = polls;
    measured.polls_that_failed = failed.length;
    if (failed.length > 0) measured.they_failed_with = failed.join("; ");
    for (const [nth, changes] of told.entries()) measured[`object ${nth}`] = changes.join("; ");
    const went_on = await going_on;
    measured.the_event_that_went_on = went_on.ended ?? null;
    measured.rows_it_wrote = went_on.ticked ?? null;
    return measured;
  },
};
