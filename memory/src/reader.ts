import Anthropic from "@anthropic-ai/sdk";
import type { Reader } from "./extract";

/** Reads with Claude. */
export function claude(apiKey: string, model: string): Reader {
  const client = new Anthropic({ apiKey });
  return async ({ system, schema, text }, signal) => {
    const answer = await client.messages.create({
      model,
      max_tokens: 16000,
      output_config: { effort: "low", format: { type: "json_schema", schema } },
      system,
      messages: [{ role: "user", content: text }],
    }, { signal });
    if (answer.stop_reason !== "end_turn") throw new Error(`the model stopped for ${answer.stop_reason}`);
    return {
      text: answer.content.map((b) => (b.type === "text" ? b.text : "")).join(""),
      input: answer.usage.input_tokens,
      output: answer.usage.output_tokens,
    };
  };
}
