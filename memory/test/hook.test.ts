import { SELF } from "cloudflare:test";
import { describe, expect, it } from "vitest";
import { HEAD, handle, settings, unseen } from "../hooks/claude-code.mjs";

const ask = ((url: string, init?: RequestInit) => SELF.fetch(url, init)) as typeof fetch;
const post = async (tenant: string, method: string, body: unknown) => {
  const r = await SELF.fetch(`https://memory.test/t/${tenant}/${method}`, { method: "POST", headers: { Authorization: "Bearer test-admin" }, body: JSON.stringify(body) });
  const answer = await r.json<{ result: any; error?: string }>();
  if (!r.ok) throw new Error(answer.error);
  return answer.result;
};
const cfgOf = (tenant: string, more: Record<string, string> = {}) => settings({ TESLADB_URL: `https://memory.test/t/${tenant}/`, TESLADB_TOKEN: "test-admin", TESLADB_ACTOR: "bot", ...more })!;
const prompt = (session: string, text: string) => ({ hook_event_name: "UserPromptSubmit", session_id: session, prompt: text });
const said = (tenant: string, session: string) =>
  post(tenant, "session", { actor: "bot", id: `claude-code:${session}` }).then((s) => (s === null ? [] : s.said.map((m: { role: string; text: string }) => [m.role, m.text])));
const given = (out: string | undefined) => (out === undefined ? undefined : (JSON.parse(out) as { hookSpecificOutput: { hookEventName: string; additionalContext: string } }).hookSpecificOutput);

const given2 = (out: string | undefined) => given(out)!.additionalContext;

describe("the hook for Claude Code", () => {
  it("puts before a prompt what was said in other sessions, and keeps the turn", async () => {
    const cfg = cfgOf("hook-a");
    // Nothing is known yet: nothing is put before the prompt, and it is kept.
    expect(await handle(prompt("s1", "My sister Ana is allergic to peanuts, remember it"), cfg, ask)).toBeUndefined();
    await handle({ hook_event_name: "Stop", session_id: "s1", last_assistant_message: "Noted: Ana is allergic to peanuts." }, cfg, ask);
    expect(await said("hook-a", "s1")).toEqual([["user", "My sister Ana is allergic to peanuts, remember it"], ["assistant", "Noted: Ana is allergic to peanuts."]]);

    const out = given(await handle(prompt("s2", "What should I cook for my sister Ana tonight?"), cfg, ask));
    expect(out!.hookEventName).toBe("UserPromptSubmit");
    expect(out!.additionalContext.startsWith(HEAD)).toBe(true);
    expect(out!.additionalContext).toMatch(/allergic to peanuts/);
    // The prompt itself is kept after the search, and so not found by it.
    expect(out!.additionalContext).not.toMatch(/cook for my sister/);
    expect(await said("hook-a", "s2")).toEqual([["user", "What should I cook for my sister Ana tonight?"]]);
    // What was said in the session itself the model has: it is not given again.
    const again = given(await handle(prompt("s2", "And what should I cook for Ana tomorrow then?"), cfg, ask));
    expect(again?.additionalContext ?? "").not.toMatch(/cook for my sister Ana tonight/);
  });

  it("does not search for a prompt of a few words, and keeps it", async () => {
    const cfg = cfgOf("hook-b");
    await handle(prompt("s1", "The deploy key of the staging server is rotated every Monday"), cfg, ask);
    const asked: string[] = [];
    const counting = ((url: string, init?: RequestInit) => (asked.push(url.split("/").pop()!), SELF.fetch(url, init))) as typeof fetch;
    expect(await handle(prompt("s2", "ok do it"), cfg, counting)).toBeUndefined();
    expect(asked).toEqual(["addMessages"]);
    expect(await said("hook-b", "s2")).toEqual([["user", "ok do it"]]);
  });

  it("only reads if it is told to keep nothing, and keeps no answer that it is not given", async () => {
    await handle(prompt("s1", "The office printer is on the third floor by the stairs"), cfgOf("hook-c"), ask);
    const reading = cfgOf("hook-c", { TESLADB_KEEP: "no" });
    expect(given(await handle(prompt("s2", "Where is the office printer in this building?"), reading, ask))!.additionalContext).toMatch(/third floor/);
    await handle({ hook_event_name: "Stop", session_id: "s2", last_assistant_message: "On the third floor." }, reading, ask);
    expect(await said("hook-c", "s2")).toEqual([]);

    await handle({ hook_event_name: "Stop", session_id: "s3", transcript_path: "/t.jsonl" }, cfgOf("hook-c"), ask);
    expect(await said("hook-c", "s3")).toEqual([]);
    // Another event is nothing to it.
    expect(await handle({ hook_event_name: "SessionEnd", session_id: "s3" }, cfgOf("hook-c"), ask)).toBeUndefined();
  });

  it("keeps the prompt also when the search fails, gives what was found also when the prompt is not kept, and says why", async () => {
    const cfg = cfgOf("hook-d");
    const told: string[] = [];
    const tell = (why: string) => void told.push(why);
    const down = (method: string) => ((url: string, init?: RequestInit) => (url.endsWith(`/${method}`) ? Promise.resolve(new Response('{"error":"down"}', { status: 503 })) : SELF.fetch(url, init))) as typeof fetch;
    expect(await handle(prompt("s1", "The spare key is under the blue flower pot"), cfg, down("context"), tell)).toBeUndefined();
    expect(await said("hook-d", "s1")).toEqual([["user", "The spare key is under the blue flower pot"]]);
    expect(given(await handle(prompt("s2", "Where did I put the spare key?"), cfg, down("addMessages"), tell))!.additionalContext).toMatch(/blue flower pot/);
    expect(await said("hook-d", "s2")).toEqual([]);
    expect(told).toEqual(["tesladb hook: context: 503 down", "tesladb hook: addMessages: 503 down"]);
    // The search is given up before the hook is, so that the prompt is still kept.
    const slow = ((url: string, init?: RequestInit) =>
      url.endsWith("/context") ? new Promise((_, fail) => init!.signal!.addEventListener("abort", () => fail(init!.signal!.reason))) : SELF.fetch(url, init)) as typeof fetch;
    const began = Date.now();
    expect(await handle(prompt("s3", "Does a slow memory hold the turn back?"), cfg, slow, tell)).toBeUndefined();
    expect(Date.now() - began).toBeLessThan(7000);
    expect(await said("hook-d", "s3")).toEqual([["user", "Does a slow memory hold the turn back?"]]);
    expect(settings({})).toBeNull();
    expect(settings({ TESLADB_URL: "https://x/t/a" })).toBeNull();
    expect(settings({ TESLADB_URL: "https://x/t/a//", TESLADB_TOKEN: "t", TESLADB_BUDGET: "none" })).toEqual({ url: "https://x/t/a", token: "t", actor: "claude-code", with: undefined, budget: 1500, keep: true });
  });

  it("does not put before a prompt what it gave in that session, until room was made there", async () => {
    const cfg = cfgOf("hook-e");
    await handle(prompt("s1", "My bike is a green Brompton with six gears"), cfg, ask);
    await handle(prompt("s1b", "My bike lock code is kept in the hallway drawer"), cfg, ask);
    const kept = new Map<string, string[]>();
    const memo = { load: async (s: string) => kept.get(s) ?? [], save: async (s: string, keys: string[]) => void kept.set(s, keys), clear: async (s: string) => void kept.delete(s) };
    const turn = async (session: string, text: string) => given(await handle(prompt(session, text), cfg, ask, console.error, memo))?.additionalContext ?? "";
    expect(await turn("s2", "What kind of bike do I have?")).toMatch(/green Brompton/);
    // Asked again of the same: nothing new, so nothing at all, not even the heading.
    expect(await turn("s2", "And how many gears does my bike have?")).not.toMatch(/Brompton|Said before/);
    // In another session it is given, and so it is once Claude Code made room.
    expect(await turn("s3", "What kind of bike do I have?")).toMatch(/green Brompton/);
    await handle({ hook_event_name: "SessionStart", session_id: "s2", source: "resume" }, cfg, ask, console.error, memo);
    expect(kept.has("s2")).toBe(true);
    await handle({ hook_event_name: "SessionStart", session_id: "s2", source: "compact" }, cfg, ask, console.error, memo);
    // What was found is held to be given only once the prompt was kept: a hook that is ended before is to give it again.
    const order: string[] = [];
    const watched = { ...memo, save: async (s2: string, keys: string[]) => (order.push("remembered"), memo.save(s2, keys)) };
    const seeing = ((url: string, init?: RequestInit) => (order.push(url.split("/").pop()!), SELF.fetch(url, init))) as typeof fetch;
    await handle(prompt("s4", "What kind of bike do I have?"), cfg, seeing, console.error, watched);
    expect(order).toEqual(["context", "addMessages", "remembered"]);
    expect(await turn("s2", "Remind me what bike I ride?")).toMatch(/green Brompton/);
  });

  it("leaves out the lines that were given and the parts with none left, and takes no more than there is room for", async () => {
    const given = new Set<string>();
    const text = "# Said before\nfirst line\nsecond line\n\n# Known facts\na fact";
    expect(await unseen(["# Who this is with\nAna", text], given, 1000)).toBe(`# Who this is with\nAna\n\n${text}`);
    expect(given.size).toBe(4);
    expect(await unseen(["# Who this is with\nAna", `${text}\nanother fact\n\n# Past work like this\na run`], given, 1000)).toBe("# Known facts\nanother fact\n\n# Past work like this\na run");
    expect(await unseen([text], given, 1000)).toBe("");
    // A line that does not fit is not given, and so not held to be: it is next time.
    const some = new Set<string>();
    expect(await unseen([text], some, 30)).toBe("# Said before\nfirst line");
    expect(await unseen([text], some, 1000)).toBe("# Said before\nsecond line\n\n# Known facts\na fact");
    // The same line twice in one context is given once, and what is no text is passed over.
    expect(await unseen([undefined, "# A\nx\nx\n\n# B\nx"], new Set(), 1000)).toBe("# A\nx");
    // The facts of a subject are set in under it: one is given with its subject, and is the same only under the same.
    const facts = new Set<string>();
    expect(await unseen(["# Known facts\nalice\n  city: Paris"], facts, 1000)).toBe("# Known facts\nalice\n  city: Paris");
    expect(await unseen(["# Known facts\nbob\n  city: Berlin\nalice\n  city: Paris\n  city: Rome\ncarl\n  city: Paris"], facts, 1000)).toBe("# Known facts\nbob\n  city: Berlin\nalice\n  city: Rome\ncarl\n  city: Paris");
    expect(await unseen(["# Known facts\nalice\n  city: Paris\n  city: Rome"], facts, 1000)).toBe("");
    // A subject for whose fact there is no room is not given alone.
    expect(await unseen(["# Known facts\ndora\n  city: Lisbon"], new Set(), "# Known facts\ndora\n".length + 5)).toBe("");
    const long = (() => Promise.resolve(Response.json({ result: { standing: "", text: `# Said before\n${Array.from({ length: 300 }, (_, i) => `line ${i} ${"x".repeat(90)}`).join("\n")}` } }))) as unknown as typeof fetch;
    const sized = async (budget: string) => given2(await handle(prompt("s9", "Tell me all there is to know"), { ...cfgOf("hook-f", { TESLADB_BUDGET: budget }), keep: false }, long)).length;
    // No more than Claude Code takes, and no more than the budget, a token as four letters.
    expect(await sized("5000")).toBeLessThanOrEqual(10_000);
    expect(await sized("5000")).toBeGreaterThan(9_800);
    expect((await sized("500")) - HEAD.length - 2).toBeLessThanOrEqual(2000);
    expect((await sized("500")) - HEAD.length - 2).toBeGreaterThan(1800);
  });
});
