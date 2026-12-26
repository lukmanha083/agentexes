// Does an agent answer better if it can search its memory itself, over MCP?
// The talks long-talk.mjs stored are asked again: the model is given the same
// context as there, and the tools of the MCP server, with what the server says
// of itself. Rows of long-talk.mjs, which hold the contexts, go in --talks.
// It costs some $0.005 a question with Haiku.
// Start `npx wrangler dev` as longmemeval.mjs says, on the store long-talk.mjs filled, with TOKEN_SECRET too, then:
//   node --env-file=.dev.vars eval/mcp.mjs --data eval/data/longmemeval_s_cleaned.json --talks <file> --run <its run> --out <file> --rounds 3 --url <url> --max-usd 0.9

import { appendFileSync } from "node:fs";
import { converse, final, judge, SMALL, spent } from "./claude.mjs";
import { args, call, choose, lines } from "./lme.mjs";

if (!args.out) throw new Error("--out is missing");
const small = { model: SMALL, max_tokens: 6000 };

async function connect(tenant) {
  const { token } = await call(tenant, "createToken", { name: "eval", actor: "bot", reads: "all", methods: ["context", "recall", "graph", "profile"] });
  const ask = async (method, params) => {
    const r = await fetch(`${args.url}/t/${tenant}/mcp`, { method: "POST", headers: { Authorization: `Bearer ${token}` }, body: JSON.stringify({ jsonrpc: "2.0", id: 1, method, params }) }).then((x) => x.json());
    if (r.error) throw new Error(r.error.message ?? r.error);
    return r.result;
  };
  const { instructions } = await ask("initialize", { protocolVersion: "2025-11-25" });
  const { tools } = await ask("tools/list");
  return {
    system: instructions,
    tools: tools.map((t) => ({ name: t.name, description: t.description, input_schema: t.inputSchema })),
    use: async (name, input) => (await ask("tools/call", { name, arguments: input })).content[0].text,
  };
}

const talks = new Map(lines(args.talks).map((r) => [r.id, r]));
const chosen = choose(args.data, talks.size).chosen.filter((q) => talks.has(q.question_id));
const done = new Set(lines(args.out).map((r) => `${r.id} ${r.round}`));
const queue = Array.from({ length: Number(args.rounds ?? 1) }, (_, i) => i + 1)
  .flatMap((round) => chosen.map((q) => ({ q, round })))
  .filter(({ q, round }) => !done.has(`${q.question_id} ${round}`));
await Promise.all(Array.from({ length: 4 }, async () => {
  for (let job; (job = queue.shift()); ) {
    const { q, round } = job;
    try {
      const memory = await connect(`long-${args.run}-${q.question_id}`);
      const content =
        "Below are parts of one long talk between a user and an assistant, some of them as a summary, with their dates. Answer the user's question from them.\n\n" +
        `<history>\n${talks.get(q.question_id).contexts.new}\n</history>\n\nToday is ${q.question_date}.\nQuestion: ${q.question}\n\n` +
        "Answer in a few sentences at most. If the chats do not hold what is needed, say so.";
      const reply = await converse({ ...memory, content, more: small });
      const { correct } = await judge(q, reply.text, small);
      appendFileSync(args.out, `${JSON.stringify({ id: q.question_id, type: q.question_type, round, right: correct, tokens: reply.input_tokens, ms: reply.ms, calls: reply.calls, said: reply.text })}\n`);
      console.error(`${round} ${q.question_id}: ${correct}, ${reply.calls.length} calls, $${spent.toFixed(3)} so far`);
    } catch (e) {
      console.error(`${q.question_id}: ${e.message}`);
      if (final(e)) queue.length = 0;
    }
  }
}));

const rows = lines(args.out);
const mean = (f) => Math.round(rows.reduce((n, r) => n + f(r), 0) / rows.length);
console.log(`${rows.filter((r) => r.right).length} of ${rows.length} right, $${spent.toFixed(3)}, ${mean((r) => r.tokens)} tokens and ${mean((r) => r.ms)} ms an answer, a tool used for ${rows.filter((r) => r.calls.length > 0).length}`);
