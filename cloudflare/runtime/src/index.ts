import { COUNTS, GIVES, TAKES } from "./module";

import { hex, MODULE_BYTES, moduleKey, type Step } from "./shard";

export { Shard } from "./shard";

const CALLS: readonly string[] = [...TAKES, ...GIVES, ...COUNTS];

/** The door of the Worker until the gateway is there (specification
 *  §10.3): each request is one call of the boundary of contract 07 to
 *  the shard it names, with the bytes of the input as its body, and is
 *  answered with what the call gave and what it cost.
 *
 *    GET  /                          what this deployment is
 *    POST /check                     the checks of a store, in a new object
 *    POST /modules                   a module file, kept in R2 under its identity if the runtime takes it;
 *                                    `?as=ID` keeps the bytes under ID unchecked, `?remove=ID` removes it, for a test
 *    POST /shard/NAME/module         the identity of a module in R2 (32 bytes), given to the shard
 *    POST /shard/NAME/call/EXPORT    one export; `?now=` for `advance`
 *    POST /shard/NAME/give/INPUT     spawn, send or whereis of a shard the pump runs; `?end` ends the object after it, for a test
 *    POST /shard/NAME/request        a spawn, answered with how the actor ended
 *    POST /shard/NAME/settle         waits until no actor is runnable
 *    POST /shard/NAME/script         a tape of calls, for a test
 *    POST /shard/NAME/fuse           `?writes=`, `&cut`: a store that fails, for a test
 *    POST /shard/NAME/watch          the alarms of its memory, for a test
 *    POST /shard/NAME/ring           `?in=`: arms the alarm by hand, for a test
 *    POST /shard/NAME/mark           `?floor=&ratio=`: when the object ends itself to give its memory back, for a test
 *    POST /shard/NAME/rows           the rows of its store
 *    POST /shard/NAME/end            ends the object
 *    POST /shard/NAME/clear          deletes its storage
 */
export default {
  async fetch(request, env): Promise<Response> {
    if (!(await allowed(request, env))) return answer(401, { error: "not allowed" });
    const url = new URL(request.url);
    const about = { compatibility_date: env.COMPATIBILITY_DATE, version: env.VERSION.id };
    if (request.method === "GET" && url.pathname === "/") return answer(200, { ...about, calls: CALLS });
    if (request.method !== "POST") return answer(404, { error: "POST /shard/NAME/call/EXPORT" });

    if (url.pathname === "/check") {
      const id = env.SHARD.newUniqueId();
      try {
        return answer(200, { ...about, ...(await env.SHARD.get(id).check()) });
      } catch (error) {
        return answer(500, { ...about, error: said(error) });
      } finally {
        // The checks leave rows; a stub of its own, since one whose
        // object broke stays broken.
        await env.SHARD.get(id).clear();
      }
    }

    if (url.pathname === "/modules") {
      try {
        const bytes = await body(request, MODULE_BYTES);
        if (bytes === null) return answer(413, { error: `a module file is at most ${MODULE_BYTES} bytes` });
        return await modules(url, bytes, env);
      } catch (error) {
        return answer(500, { error: said(error) });
      }
    }

    const asked = /^\/shard\/([a-z0-9_-]{1,64})\/((?:call|give)\/([a-z_]+)|request|settle|script|fuse|watch|ring|mark|module|rows|end|clear)$/.exec(url.pathname);
    if (asked === null) return answer(404, { error: "POST /shard/NAME/call/EXPORT" });
    const [, name, what, call] = asked;
    const shard = env.SHARD.get(env.SHARD.idFromName(name!));
    try {
      if (what === "rows") return answer(200, await shard.rows());
      if (what === "clear") return answer(200, { cleared: (await shard.clear()) === undefined });
      if (what === "end") {
        // The call fails at its caller with what the object ended with.
        try {
          await shard.end();
        } catch (error) {
          return answer(200, { ended: said(error) });
        }
        return answer(500, { error: "the object did not end" });
      }
      if (what === "settle") return answer(200, await shard.settle());
      if (what === "module") {
        const input = await body(request, 32);
        if (input === null || input.length !== 32) return answer(400, { error: "the identity of a module is 32 bytes" });
        const identity = hex(input);
        const fetched = await shard.module(identity);
        if (fetched.error === "absent") return answer(404, { ...fetched, identity });
        if (fetched.error === "hash_mismatch") return answer(422, { ...fetched, identity });
        return answer(200, { ...fetched, identity });
      }
      if (what === "watch") return answer(200, await shard.watch());
      if (what === "ring") {
        const text = url.searchParams.get("in");
        const ms = Number(text);
        if (!text || !Number.isSafeInteger(ms) || ms < 0) return answer(400, { error: "in must be a whole number from 0 up" });
        await shard.ring(ms);
        return answer(200, { in: ms });
      }
      if (what === "mark") {
        const floor = Number(url.searchParams.get("floor"));
        const ratio = Number(url.searchParams.get("ratio"));
        if (!Number.isSafeInteger(floor) || floor < 0 || !(ratio > 0)) {
          return answer(400, { error: "floor must be a whole number from 0 up, and ratio more than 0" });
        }
        await shard.mark({ floor, ratio });
        return answer(200, { floor, ratio });
      }
      if (what === "script") {
        // Held before the object is asked: a script takes the place of
        // the instance that is there.
        const steps = await request.json().catch(() => null);
        if (!tape(steps)) return answer(400, { error: "a tape is a list of steps: call, and input, now, writes" });
        return answer(200, await shard.script(steps));
      }
      if (what === "fuse") {
        const text = url.searchParams.get("writes");
        const writes = Number(text);
        if (!text || !Number.isSafeInteger(writes) || writes < 0) return answer(400, { error: "writes must be a whole number from 0 up" });
        await shard.fuse(writes, url.searchParams.has("cut"));
        return answer(200, { writes });
      }
      if (what === "request" || what!.startsWith("give/")) {
        const input = new Uint8Array(await request.arrayBuffer());
        if (what !== "request" && call !== "spawn" && call !== "send" && call !== "whereis") {
          return answer(404, { error: "give/spawn, give/send or give/whereis" });
        }
        let given;
        if (what === "request") given = await shard.request(input);
        else {
          const end = url.searchParams.has("end");
          try {
            given = await shard.give(call as "spawn", input, end);
          } catch (error) {
            // The object ended itself once the input was committed.
            if (!end) throw error;
            return answer(200, { ended: said(error) });
          }
        }
        const { output, reason, ...rest } = given as { output?: Uint8Array; reason?: Uint8Array };
        return answer(200, {
          ...rest,
          ...(output === undefined ? {} : { output: hex(output) }),
          ...(reason === undefined ? {} : { reason: hex(reason) }),
        });
      }
      if (!CALLS.includes(call!)) return answer(404, { error: `no export ${call}`, calls: CALLS });
      const now = Number(url.searchParams.get("now") ?? "0");
      if (!Number.isSafeInteger(now) || now < 0) return answer(400, { error: "now must be a whole number from 0 up" });
      const input = new Uint8Array(await request.arrayBuffer());
      const { output, ...rest } = await shard.call(call!, input, now);
      return answer(200, { ...rest, output: hex(output), memory_bytes: await shard.memory_bytes() });
    } catch (error) {
      return answer(500, { error: said(error) });
    }
  },
} satisfies ExportedHandler<Env>;

/** The body of `request`, read until it is more than `most` bytes: then
 *  null, and the rest is not read. */
async function body(request: Request, most: number): Promise<Uint8Array | null> {
  if (request.body === null) return new Uint8Array();
  const parts: Uint8Array[] = [];
  let length = 0;
  const reader = request.body.getReader();
  for (;;) {
    const { done, value } = await reader.read();
    if (done) break;
    length += value.byteLength;
    if (length > most) {
      await reader.cancel();
      return null;
    }
    parts.push(value);
  }
  const bytes = new Uint8Array(length);
  let at = 0;
  for (const part of parts) {
    bytes.set(part, at);
    at += part.byteLength;
  }
  return bytes;
}

/** An identity of a module in text: 64 lower-case hexadecimal digits
 *  (contract 03 §3). */
const IDENTITY = /^[0-9a-f]{64}$/;

/** `POST /modules`: keeps a module file in R2 under its identity, once
 *  the runtime has taken it as `ravm_load` takes one, in an object of its
 *  own that opens no shard; or, for a test, keeps bytes under an
 *  identity unchecked, or removes what is under one. */
async function modules(url: URL, bytes: Uint8Array, env: Env): Promise<Response> {
  const as = url.searchParams.get("as");
  const remove = url.searchParams.get("remove");
  for (const identity of [as, remove]) {
    if (identity !== null && !IDENTITY.test(identity)) return answer(400, { error: "an identity is 64 lower-case hexadecimal digits" });
  }
  if (remove !== null) {
    await env.MODULES.delete(moduleKey(remove));
    return answer(200, { removed: remove });
  }
  if (as !== null) {
    await env.MODULES.put(moduleKey(as), bytes);
    return answer(200, { identity: as, checked: false });
  }
  // A name no shard has: the regex of the shards takes no "~".
  const { result, identity } = await env.SHARD.get(env.SHARD.idFromName("~modules")).validate(bytes);
  if (identity === null) return answer(422, { result, error: "the runtime does not take these bytes as a module" });
  await env.MODULES.put(moduleKey(identity), bytes);
  return answer(200, { result, identity, checked: true });
}

/** Whether the request carries the token of this deployment. The address
 *  of a Worker is public and a shard costs what it writes, so nothing is
 *  answered without it; a deployment without the secret answers nobody. */
async function allowed(request: Request, env: Env): Promise<boolean> {
  if (!env.RUNTIME_TOKEN) return false;
  const given = request.headers.get("Authorization") ?? "";
  const [mine, theirs] = await Promise.all(
    [`Bearer ${env.RUNTIME_TOKEN}`, given].map((text) =>
      crypto.subtle.digest("SHA-256", new TextEncoder().encode(text)),
    ),
  );
  return crypto.subtle.timingSafeEqual(mine!, theirs!);
}

/** Whether `steps` is a tape as `Shard.script` takes it. */
function tape(steps: unknown): steps is Step[] {
  const count = (value: unknown) => value === undefined || (Number.isSafeInteger(value) && (value as number) >= 0);
  const hexed = (value: unknown) => value === undefined || (typeof value === "string" && /^(?:[0-9a-f]{2})*$/.test(value));
  return (
    Array.isArray(steps) &&
    steps.every(
      (step: unknown) =>
        typeof step === "object" &&
        step !== null &&
        typeof (step as Step).call === "string" &&
        hexed((step as Step).input) &&
        count((step as Step).now) &&
        count((step as Step).writes),
    )
  );
}

function said(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}

function answer(status: number, body: unknown): Response {
  return new Response(`${JSON.stringify(body, null, 2)}\n`, {
    status,
    headers: { "Content-Type": "application/json; charset=utf-8" },
  });
}
