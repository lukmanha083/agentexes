// What the LongMemEval scripts share: the arguments, the calls to the shard,
// the writing of a question's history into it, and the choice of questions.

import { existsSync, readFileSync } from "node:fs";

/** `--name value`, `--name=value` for one that begins with "--", or `--name` alone, which is true. A value may have spaces. */
export const args = {};
for (const [i, a] of process.argv.entries()) {
  if (i < 2 || !a.startsWith("--")) continue;
  const [, name, value] = /^--([^=]*)(?:=(.*))?$/s.exec(a);
  const next = process.argv[i + 1];
  args[name] = value ?? (next === undefined || next.startsWith("--") ? true : next);
}
export const URL_ = args.url ?? "http://127.0.0.1:8787";
const TOKEN = process.env.CLOUD_ADMIN_TOKEN ?? "eval";

export async function call(tenant, method, body, actor) {
  const response = await fetch(`${URL_}/t/${tenant}/${method}`, {
    method: "POST",
    headers: { Authorization: `Bearer ${TOKEN}`, ...(actor && { "X-Actor": actor }) },
    body: JSON.stringify(body),
  });
  const answer = await response.json();
  if (!response.ok) throw new Error(`${method}: ${response.status} ${answer.error}`);
  return answer.result;
}

/** "2023/05/20 (Sat) 02:21" as milliseconds. */
export function time(date) {
  const [, y, mo, d, h, mi] = /(\d+)\/(\d+)\/(\d+) \(\w+\) (\d+):(\d+)/.exec(date);
  return Date.UTC(+y, +mo - 1, +d, +h, +mi);
}

/** The rows an earlier run kept in a file, if there was one. */
export const lines = (file) => (existsSync(file) ? readFileSync(file, "utf8").split("\n").filter(Boolean).map((l) => JSON.parse(l)) : []);

/** Waits until all that was written is in the vector index. */
export async function flush(tenant) {
  for (;;) {
    const { pending, error } = await call(tenant, "flushIndex");
    if (error) throw new Error(`index: ${error}`);
    if (pending === 0) break;
  }
}

const FILLED = "eval-filled";
export const isFilled = async (tenant) => (await call(tenant, "entity", FILLED)) !== null;
/**
 * Fills a tenant or a space if it is not filled, and says whether it did. One
 * that was left half filled is refused, as what is measured there says nothing.
 */
export async function fillOnce(tenant, fill, begun = async () => (await call(tenant, "head")) > 0) {
  if (await isFilled(tenant)) return false;
  if (await begun()) throw new Error(`${tenant} was filled in part, or before that was marked: take another --run, or an empty store`);
  await fill();
  await markFilled(tenant);
  return true;
}
export async function markFilled(tenant) {
  // A space has the types of its tenant.
  if (!tenant.includes("/s/")) await call(tenant, "defineOntology", { types: ["eval"] });
  if (!(await isFilled(tenant))) await call(tenant, "transact", [{ op: "entity", id: FILLED, type: "eval" }]);
}

export async function ingest(tenant, q, reuse = false) {
  const ops = [];
  const sessionOf = new Map(); // turn id -> session id
  const evidence = new Set(); // turn ids marked as holding the answer
  q.haystack_sessions.forEach((turns, s) => {
    const session = `s${s}`;
    const at = time(q.haystack_dates[s]);
    ops.push({ op: "entity", id: session, type: "session" });
    ops.push({ op: "assert", subject: session, predicate: "date", value: q.haystack_dates[s], validFrom: at });
    turns.forEach((turn, t) => {
      const id = `s${s}t${t}`;
      sessionOf.set(id, q.haystack_session_ids[s]);
      if (turn.has_answer) evidence.add(id);
      ops.push({ op: "entity", id, type: "turn" });
      ops.push({ op: "assert", subject: id, predicate: "text", value: turn.content || "(empty)", validFrom: at });
      ops.push({ op: "assert", subject: id, predicate: "role", value: turn.role, validFrom: at });
      ops.push({ op: "assert", subject: id, predicate: "in_session", value: session, validFrom: at });
      if (t > 0) ops.push({ op: "assert", subject: id, predicate: "follows", value: `s${s}t${t - 1}`, validFrom: at });
    });
  });
  if (reuse) {
    if ((await call(tenant, "head")) === 0) throw new Error(`${tenant} holds nothing to reuse`);
  } else {
    await call(tenant, "defineOntology", {
      types: ["session", "turn"],
      predicates: {
        date: { domain: "session", kind: "string" },
        text: { domain: "turn", kind: "string", search: true },
        role: { domain: "turn", kind: "string" },
        in_session: { domain: "turn", kind: "ref", range: "session" },
        follows: { domain: "turn", kind: "ref", range: "turn" },
      },
    });
    for (let i = 0; i < ops.length; i += 400) await call(tenant, "transact", ops.slice(i, i + 400));
    // Before the index: that can be filled at any time.
    await markFilled(tenant);
  }
  await flush(tenant);
  return { sessionOf, evidence, turns: sessionOf.size };
}

/** The first questions of each type in the file, the same number of each; abstention left out. */
export function choose(file, n) {
  const all = JSON.parse(readFileSync(file, "utf8")).filter((q) => !q.question_id.endsWith("_abs"));
  const types = [...new Set(all.map((q) => q.question_type))].sort();
  return {
    types,
    chosen: types.flatMap((type) => all.filter((q) => q.question_type === type).slice(0, Math.ceil(n / types.length))),
  };
}
