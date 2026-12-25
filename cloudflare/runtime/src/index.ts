import { WorkerEntrypoint } from "cloudflare:workers";
import type { Bound } from "./calls";
import { COUNTS, GIVES, TAKES } from "./module";

import { answer, body, said } from "./http";
import { gateway, place } from "./gateway";
import { keep, Refused, registered, wanted, write } from "./registry";
import { FAULTS, hex, MISHAPS, MODULE_BYTES, moduleKey, type Fault, type Mishap, type Step } from "./shard";

export { Shard } from "./shard";

/** A service for the tests of `http.fetch`, which a resource names by
 *  its binding (`ctx.exports.Echo`) and nothing reaches from outside:
 *  it answers with what it was asked, and with whether the header the
 *  host adds for it was the secret of the Worker. `/status/N` answers
 *  with that status, and `/away` with a redirect. */
export class Echo extends WorkerEntrypoint<Env> {
  override async fetch(request: Request): Promise<Response> {
    const url = new URL(request.url);
    const status = /\/status\/([1-5][0-9]{2})$/.exec(url.pathname);
    if (status !== null) return new Response(null, { status: Number(status[1]) });
    if (url.pathname.endsWith("/away")) return new Response(null, { status: 302, headers: { Location: "https://elsewhere.example/" } });
    const body = new TextDecoder().decode(await request.arrayBuffer());
    const said = {
      method: request.method,
      path: url.pathname + url.search,
      key: /^[0-9a-f]{64}\.s[0-9]+\.a[0-9]+\.t[0-9]+\.c[0-9]+$/.test(request.headers.get("Idempotency-Key") ?? "") ? "a key" : "none",
      secret: request.headers.get("X-Echo-Secret") === `Bearer ${this.env.RUNTIME_TOKEN}`,
      asked: request.headers.get("X-Asked"),
      body,
    };
    return new Response(JSON.stringify(said), { status: 200, headers: { "X-Echo": "said" } });
  }
}

/** The name of the object of a shard. */
const SHARD_NAME = /^[a-z0-9_-]{1,64}$/;

const CALLS: readonly string[] = [...TAKES, ...GIVES, ...COUNTS, "batch"];

/** The door of the Worker, for the scripts; the gateway is beside it (specification
 *  §10.3): each request is one call of the boundary of contract 07 to
 *  the shard it names, with the bytes of the input as its body, and is
 *  answered with what the call gave and what it cost.
 *
 *    GET  /                          what this deployment is
 *    POST /check                     the checks of a store, in a new object
 *    POST /gateway/NAME/start        a root actor spawned by its module and function, which registers NAME itself
 *    POST /gateway/NAME/send         a message to the actor that holds NAME (specification §10.7)
 *    POST /gateway/NAME/request      a request actor spawned, answered with how it ended
 *    POST /gateway/start             a root actor without a name, on a shard that has room: its address (specification §10.6)
 *    POST /gateway/ADDRESS/send      a message to the actor of an address, SHARD.SERIAL, and /request about it
 *    GET  /registry                  what the registry has: the shards, the slot table, the modules (specification §10.3)
 *    POST /registry                  `{"shards": […], "modules": […]}`, and `"slots": […]` for a slot table: a deployment, written to the registry
 *    POST /modules                   a module file, kept in R2 under its identity if the runtime takes it, and in the registry
 *    POST /shard/NAME/module         the identity of a module in R2 (32 bytes), given to the shard
 *    POST /shard/NAME/call/EXPORT    one export; `?now=` for `advance`
 *    POST /shard/NAME/give/INPUT     spawn, start, send or whereis of a shard the pump runs; `?end` ends the object after it, for a test
 *    POST /shard/NAME/request        a spawn, answered with how the actor ended
 *    POST /shard/NAME/settle         waits until no actor is runnable
 *    POST /shard/NAME/script         a tape of calls, and of `rows` between them, for a test
 *    POST /shard/NAME/measure        steps made once and steps made many times, and what they wrote and left, for a measurement
 *    POST /shard/NAME/fuse           `?writes=`, `&cut`: a store that fails, for a test
 *    POST /shard/NAME/watch          the alarms of its memory, for a test
 *    POST /shard/NAME/ring           `?in=`: arms the alarm by hand, for a test
 *    POST /shard/NAME/mark           `?floor=&ratio=`: when the object ends itself to give its memory back, for a test
 *    POST /shard/NAME/bloat          `?mib=`: has the object take memory until the platform resets it, for a test
 *    POST /shard/NAME/peers          `{"INDEX": "NAME", …}`: which object is which shard of the namespace
 *    POST /shard/NAME/deliver        a batch of another shard, answered with the mark when it is applied (contract 08 §11.2)
 *    POST /shard/NAME/network        `["lose", "twice", …]`: what its next calls to other shards do, for a test; `["cut"]` loses every one until another list
 *    POST /shard/NAME/bind           `{"NAME": {"binding": …, "headers": …}, …}`: what stands behind the names of its resources, before it is opened
 *    POST /shard/NAME/mishaps        `["fail", "end-begun", …]`: what happens to the next requests of its actors to the host, for a test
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
    if (url.pathname === "/registry" && (request.method === "GET" || request.method === "POST")) {
      try {
        if (request.method === "GET") return answer(200, { registry: await registered(env.REGISTRY) });
        // A slot table of single slots is some 200 KB.
        const text = await body(request, 1 << 20);
        if (text === null) return answer(413, { error: "a deployment is at most 1 MiB" });
        let deployment: unknown;
        try {
          deployment = JSON.parse(new TextDecoder("utf-8", { fatal: true }).decode(text));
        } catch {
          return answer(400, { error: "the body is JSON" });
        }
        return answer(200, { registry: await write(env.REGISTRY, wanted(deployment), env.VERSION.id) });
      } catch (error) {
        if (error instanceof Refused) return answer(error.status, { error: error.message });
        return answer(500, { error: said(error) });
      }
    }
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

    if (url.pathname === "/gateway/start") {
      try {
        return await place(request, env.SHARD, env.REGISTRY);
      } catch (error) {
        return answer(500, { error: said(error) });
      }
    }

    const gate = /^\/gateway\/([^/]+)\/(start|send|request)$/.exec(url.pathname);
    if (gate !== null) {
      try {
        return await gateway(request, gate[1]!, gate[2]!, env.SHARD, env.REGISTRY);
      } catch (error) {
        return answer(500, { error: said(error) });
      }
    }

    if (url.pathname === "/modules") {
      try {
        const bytes = await body(request, MODULE_BYTES);
        if (bytes === null) return answer(413, { error: `a module file is at most ${MODULE_BYTES} bytes` });
        return await modules(bytes, env);
      } catch (error) {
        return answer(500, { error: said(error) });
      }
    }

    const asked = /^\/shard\/([a-z0-9_-]{1,64})\/((?:call|give)\/([a-z_]+)|request|settle|script|measure|fuse|watch|ring|mark|bloat|module|peers|deliver|network|bind|mishaps|rows|end|clear)$/.exec(url.pathname);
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
      if (what === "peers") {
        const table: unknown = await request.json().catch(() => null);
        const entries = typeof table === "object" && table !== null && !Array.isArray(table) ? Object.entries(table) : null;
        if (entries === null || !entries.every(([index, name]) => /^[1-9][0-9]{0,9}$/.test(index) && Number(index) < 2 ** 32 && typeof name === "string" && SHARD_NAME.test(name))) {
          return answer(400, { error: "peers are an object of the index of a shard and the name of its object" });
        }
        await shard.peers(table as Record<string, string>);
        return answer(200, { peers: entries.length });
      }
      if (what === "deliver") {
        // No batch is larger (contract 08 §5.3).
        const batch = await body(request, 4 << 20);
        if (batch === null) return answer(413, { error: "a batch is at most 4 MiB" });
        return answer(200, await shard.deliver(batch));
      }
      if (what === "network") {
        const faults: unknown = await request.json().catch(() => null);
        if (!Array.isArray(faults) || faults.length > 10_000 || !faults.every((fault) => (FAULTS as readonly unknown[]).includes(fault))) {
          return answer(400, { error: `faults are a list of ${FAULTS.join(", ")}` });
        }
        await shard.network(faults as Fault[]);
        return answer(200, { faults: faults.length });
      }
      if (what === "bind") {
        const bound: unknown = await request.json().catch(() => null);
        if (typeof bound !== "object" || bound === null || Array.isArray(bound)) return answer(400, { error: "an object of the names of resources" });
        return answer(200, { bound: await shard.bind(bound as Record<string, Bound>) });
      }
      if (what === "mishaps") {
        const mishaps: unknown = await request.json().catch(() => null);
        if (!Array.isArray(mishaps) || mishaps.length > 1_000 || !mishaps.every((mishap) => (MISHAPS as readonly unknown[]).includes(mishap))) {
          return answer(400, { error: `mishaps are a list of ${MISHAPS.join(", ")}` });
        }
        await shard.mishaps(mishaps as Mishap[]);
        return answer(200, { mishaps: mishaps.length });
      }
      if (what === "ring") {
        const text = url.searchParams.get("in");
        const ms = Number(text);
        if (!text || !Number.isSafeInteger(ms) || ms < 0) return answer(400, { error: "in must be a whole number from 0 up" });
        await shard.ring(ms);
        return answer(200, { in: ms });
      }
      if (what === "bloat") {
        const mib = Number(url.searchParams.get("mib"));
        if (!Number.isSafeInteger(mib) || mib < 8 || mib > 512) return answer(400, { error: "mib must be a whole number from 8 to 512" });
        return answer(200, await shard.bloat(mib));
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
        const life = url.searchParams.get("life");
        if (life !== null && life !== "first" && life !== "next") return answer(400, { error: "life is first or next" });
        const stepped = await shard.script(steps, life ?? undefined);
        return stepped === null ? answer(409, { error: "no_life" }) : answer(200, stepped);
      }
      if (what === "measure") {
        const asked: unknown = await request.json().catch(() => null);
        const { setup, round, rounds, stored } = (asked ?? {}) as { setup?: unknown; round?: unknown; rounds?: unknown; stored?: unknown };
        if (!tape(setup) || !tape(round) || !Number.isSafeInteger(rounds) || (rounds as number) < 0 || (rounds as number) > 10_000_000) {
          return answer(400, { error: "a measurement is setup and round, two lists of steps, and rounds, a count" });
        }
        return answer(200, await shard.measure(setup, round, rounds as number, stored === true));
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
        if (what !== "request" && call !== "spawn" && call !== "start" && call !== "send" && call !== "whereis") {
          return answer(404, { error: "give/spawn, give/start, give/send or give/whereis" });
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

/** `POST /modules`: keeps a module file in R2 under its identity, once
 *  the runtime has taken it as `ravm_load` takes one, in an object of its
 *  own that opens no shard. */
async function modules(bytes: Uint8Array, env: Env): Promise<Response> {
  // A name no shard has: the regex of the shards takes no "~".
  const { result, identity } = await env.SHARD.get(env.SHARD.idFromName("~modules")).validate(bytes);
  if (identity === null) return answer(422, { result, error: "the runtime does not take these bytes as a module" });
  await env.MODULES.put(moduleKey(identity), bytes);
  await keep(env.REGISTRY, identity, bytes.length, moduleKey(identity));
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
        count((step as Step).writes) &&
        count((step as Step).from) &&
        count((step as Step).every) &&
        (step as Step).every !== 0,
    )
  );
}
