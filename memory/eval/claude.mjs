// What the scripts that call the Claude API share: the call and its cost, the
// question put to the model, and the judge.

import Anthropic from "@anthropic-ai/sdk";
import { args, time } from "./lme.mjs";

export const MODEL = "claude-opus-5-5";
export const SMALL = "claude-haiku-5-5";
// Dollars for a million tokens; of the small model, for prompts of up to 100,000.
const PRICES = {
  [MODEL]: { input: 4, output: 20, cacheWrite: 5, cacheRead: 0.2 },
  "claude-sonnet-5-5": { input: 2, output: 10, cacheWrite: 2.5, cacheRead: 0.1 },
  [SMALL]: { input: 0.1, output: 0.5, cacheWrite: 0.125, cacheRead: 0.01 },
};
const MAX_USD = Number(args["max-usd"] ?? 5);
if (!(MAX_USD > 0) || Object.keys(args).some((k) => k.includes("="))) throw new Error("write the limit as --max-usd 0.8");

const client = new Anthropic({ maxRetries: 5 });
export let spent = 0;

export async function ask(request) {
  if (spent >= MAX_USD) throw new Error(`stopped: $${spent.toFixed(2)} spent of $${MAX_USD}`);
  const price = PRICES[request.model ?? MODEL];
  if (price === undefined) throw new Error(`no price is known of ${request.model}: add it to PRICES`);
  const started = performance.now();
  const message = await client.messages.stream({ model: MODEL, max_tokens: 16000, ...request }).finalMessage();
  const { input_tokens: fresh, output_tokens, cache_creation_input_tokens: written, cache_read_input_tokens: read } = message.usage;
  const usd = (fresh * price.input + output_tokens * price.output + written * price.cacheWrite + read * price.cacheRead) / 1e6;
  const input_tokens = fresh + written + read;
  spent += usd;
  if (!["end_turn", "tool_use"].includes(message.stop_reason)) throw new Error(`the model stopped for ${message.stop_reason}`);
  const text = message.content.filter((b) => b.type === "text").map((b) => b.text).join("");
  return { text, content: message.content, input_tokens, output_tokens, usd, ms: performance.now() - started };
}

/** Turns as a model reads them, in the order they were said: the same form for every context. */
export function render(q, wanted) {
  return q.haystack_sessions
    .map((turns, s) => ({ s, at: time(q.haystack_dates[s]), turns: turns.map((t, i) => ({ ...t, id: `s${s}t${i}` })) }))
    .sort((a, b) => a.at - b.at)
    .map(({ s, turns }) => {
      const kept = turns.filter((t) => wanted === null || wanted.has(t.id));
      if (kept.length === 0) return "";
      return `<session date="${q.haystack_dates[s]}">\n${kept.map((t) => `${t.role}: ${t.content}`).join("\n")}\n</session>`;
    })
    .filter(Boolean)
    .join("\n");
}

export function answer(q, history, what = "parts of past chats between a user and an assistant", more = {}) {
  return ask({
    output_config: { effort: "medium" },
    ...more,
    messages: [
      {
        role: "user",
        content:
          `Below are ${what}, with their dates. Answer the user's question from them.\n\n` +
          `<history>\n${history}\n</history>\n\nToday is ${q.question_date}.\nQuestion: ${q.question}\n\n` +
          `Answer in a few sentences at most. If the chats do not hold what is needed, say so.`,
      },
    ],
  });
}

/**
 * An answer from a model that asks the memory itself, by `tools`; `use` runs
 * one. The tokens, the money and the time are of all its calls together.
 */
export async function converse({ content, tools, use, system, more = {} }) {
  const messages = [{ role: "user", content }];
  const total = { input_tokens: 0, usd: 0, ms: 0, calls: [] };
  for (let round = 0; round < 10; round++) {
    const reply = await ask({
      output_config: { effort: "medium" },
      // Each round sends again all that came before it.
      ...(tools && { cache_control: { type: "ephemeral" } }),
      ...more, system, tools, messages,
    });
    for (const f of ["input_tokens", "usd", "ms"]) total[f] += reply[f];
    const asked = reply.content.filter((b) => b.type === "tool_use");
    if (asked.length === 0) return { ...total, text: reply.text };
    messages.push({ role: "assistant", content: reply.content });
    const results = [];
    for (const { id, name, input } of asked) {
      total.calls.push({ name, input });
      results.push({ type: "tool_result", tool_use_id: id, content: await use(name, input) });
    }
    messages.push({ role: "user", content: results });
  }
  throw new Error("no answer after 10 rounds");
}

/** The judge sees the question, the right answer and the response, and not which context it came from. The rules are after those of LongMemEval. */
export async function judge(q, response, more = {}) {
  const preference = q.question_type === "single-session-preference";
  const verdict = await ask({
    ...more,
    output_config: {
      effort: "medium",
      format: {
        type: "json_schema",
        schema: {
          type: "object",
          properties: { reason: { type: "string" }, correct: { type: "boolean" } },
          required: ["reason", "correct"],
          additionalProperties: false,
        },
      },
    },
    messages: [
      {
        role: "user",
        content:
          (preference
            ? "The reference describes what a good personalised response takes into account. The response is correct if it uses the user's own information rightly; it need not cover every point of the reference."
            : "The response is correct if it states the reference answer or its equivalent, or holds all the steps to it. It is wrong if it gives only a part, contradicts it, or says it does not know. If it mentions outdated information beside the right, current answer, it is correct. An error of one in a count of days, weeks or months is not held against it.") +
          `\n\nQuestion: ${q.question}\nReference: ${q.answer}\nResponse: ${response}\n\nIs the response correct?`,
      },
    ],
  });
  return { ...JSON.parse(verdict.text), usd: verdict.usd };
}

/** Whether to give up: the money is spent, or the API will refuse the next call too. */
export function final(e) {
  return spent >= MAX_USD || e instanceof Anthropic.AuthenticationError || e instanceof Anthropic.BadRequestError;
}
