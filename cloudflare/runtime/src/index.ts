import { WorkerEntrypoint } from "cloudflare:workers";
import { KINDS, MAX_TRACED } from "./trace";
import { given, type Bound } from "./calls";
import { COUNTS, GIVES, TAKES } from "./module";

import { BUILD } from "./built/build";
import { answer, body, said } from "./http";
import { cleared } from "./files";
import { gateway, holder, inspect, place } from "./gateway";
import { built, declaredQuotas, keep, keepBuild, keyed, keyOf, keys, limit, leveling, NAMESPACE, raiseLevel, Refused, register, registered, releaseOf, releases, rightsOf, unkeyed, wanted, write, type Key } from "./registry";
import { FAULTS, hex, MARK, MISHAPS, MODULE_BYTES, moduleKey, RELEASE_MODULES, type Fault, type Mishap, type Step } from "./shard";

import { TROUBLES, type Trouble } from "./stand";

export { Shard } from "./shard";
export { Stand } from "./stand";
export { Vessel } from "./vessel";
export { Quotas } from "./quotas";
export { Files } from "./files";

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

/** The exports the door calls as they are. Not those the object keeps
 *  something of its own beside: what it took away with `retire`, which
 *  has a door of its own, and that it turned the fetching on. */
const CALLS: readonly string[] = [...TAKES.filter((name) => name !== "retire" && name !== "fetching"), ...GIVES, ...COUNTS, "batch"];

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
 *    POST /gateway/NAME/inspect      what the actor that holds NAME is, and /gateway/ADDRESS/inspect; /gateway/inspect with `{"shard": NUMBER}` what a shard is (contract 10 §4.5)
 *    GET  /registry                  what the registry has: the shards, the slot table, the modules (specification §10.3)
 *    POST /registry                  `{"shards": […], "modules": […]}`, and `"slots": […]` for a slot table, `"resources": […]` and `"entries": […]` (contract 09 §2): a deployment, written to the registry
 *    GET  /keys                      the keys of callers from outside (contract 09 §8): their names and rights
 *    POST /keys                      `{"name", "digest", "rights"}`: a key, by the SHA-256 of its secret; `{"name", "remove": true}` takes one away
 *    GET  /level                     the level of the deployment, its deploys and what its shards said of their builds (contract 10 §6.3)
 *    POST /level                     `{"build", "oldest", "newest"}` and `"wait_ms"`: the deployment was given a build; `{"build", "keep": true}` keeps it; `{"level"}` raises the level to the next
 *    GET  /quotas                    the quotas of the deployment (contract 10 §2), what the counter has of each, and what was refused
 *    POST /quotas                    `{"name", "amount"}` and `"key"` for one of a key: a quota; `{"name", "remove": true}` takes one away; for a test, `{"clear": true}` forgets the counts and `{"end": true}` ends the counter's object
 *    POST /shard/NAME/resources      gives the shard the resources of the registry, for its lives from the next on
 *
 *  All of it is for the key that may do everything, which is the token
 *  of the deployment; another key reaches the gateway and nothing else.
 *    POST /modules                   a module file, kept in R2 under its identity if the runtime takes it, and in the registry
 *    POST /shard/NAME/module         the identity of a module in R2 (32 bytes), given to the shard
 *    GET  /releases                  the releases that were registered last, and the one of the deployment
 *    POST /releases                  `{"modules": […]}`: the identities of modules that were kept, registered as the next release if they are one (specification §11)
 *    POST /shard/NAME/release        `{"release": NUMBER}`: the modules of a release, held by the shard, and the release declared to it
 *    POST /shard/NAME/follow         `{"release": NUMBER}`: the shard, if it is open, comes to that release of the registry by itself, as it does when the gateway names it
 *    POST /shard/NAME/retire         takes away the releases no actor of the shard is of, and the modules none needs then (specification §11); `?rows=1` takes the rows of the modules too, for a test
 *    POST /shard/NAME/call/EXPORT    one export; `?now=` for `advance`
 *    POST /shard/NAME/give/INPUT     spawn, start, send or whereis of a shard the pump runs; `?end` ends the object after it, for a test
 *    POST /shard/NAME/request        a spawn, answered with how the actor ended
 *    POST /shard/NAME/settle         waits until no actor is runnable
 *    POST /shard/NAME/script         a tape of calls, and of `rows` between them, for a test
 *    POST /shard/NAME/measure        steps made once and steps made many times, and what they wrote and left, for a measurement
 *    POST /shard/NAME/fuse           `?writes=`, `&cut`: a store that fails, for a test
 *    POST /shard/NAME/watch          the alarms of its memory, for a test
 *    POST /shard/NAME/ring           `?in=`: arms the alarm by hand, for a test
 *    POST /shard/NAME/mark           `?floor=&ratio=&ceiling=`: when the object ends itself to give its memory back, for a test
 *    POST /shard/NAME/strain         `?wait=&clear=&runnable=`: the marks the shard is overloaded by, two in milliseconds and a count of actors, for a test
 *    POST /shard/NAME/tracing        `{"kinds": ["slices", "turns", "messages", "calls", "exits"], "only": ["SERIAL", …]}`: what the shard is traced by (contract 10 §5.1), in every life of its object; no kind turns it off
 *    POST /shard/NAME/trace          the oldest records of the trace that were not read (contract 10 §5.2), which are forgotten, and `more` if some are left
 *    POST /shard/NAME/bloat          `?mib=`: has the object take memory until the platform resets it, for a test
 *    POST /shard/NAME/peers          `{"INDEX": "NAME", …}`: which object is which shard of the namespace
 *    POST /shard/NAME/deliver        a batch of another shard, answered with the mark when it is applied (contract 08 §11.2)
 *    POST /shard/NAME/network        `["lose", "twice", …]`: what its next calls to other shards do, for a test; `["cut"]` loses every one until another list
 *    POST /shard/NAME/bind           `{"NAME": {"binding": …, "headers": …}, …}`: what stands behind the names of its resources, before it is opened
 *    POST /shard/NAME/mishaps        `["fail", "end-begun", …]`: what happens to the next requests of its actors to the host, for a test
 *    POST /shard/NAME/rows           the rows of its store
 *    POST /shard/NAME/end            ends the object
 *    POST /shard/NAME/clear          deletes its storage
 *    POST /stand/NAME/troubles       `["lose-before", …]`: what happens to the next calls of the stand-in of a sandbox, for a test
 *    POST /stand/NAME/clear          deletes what it holds
 *    POST /vessel/NAME/stop          ends the instance of the Container NAME, one of a test (`vs-…`, `sb-…`)
 *    POST /files/NAME/clear          deletes the transfers and the store of the sandbox NAME in the bucket `FILES`, one of a test (`sb-…`)
 *    POST /sandbox/NAME/clear        deletes the sandbox NAME of the binding `SANDBOX`, one of a test (`sb-…`)
 */
export default {
  async fetch(request, env): Promise<Response> {
    let key: Key | null;
    try {
      key = await allowed(request, env);
    } catch (error) {
      return answer(503, { error: "no_registry", message: said(error) }, { "Retry-After": "1" });
    }
    if (key === null) return answer(401, { error: "not allowed" });
    const url = new URL(request.url);
    // A key of the deployment's callers is for the gateway (contract 09 §8).
    if (key.rights.admin !== true && !(request.method === "POST" && url.pathname.startsWith("/gateway/"))) {
      return answer(403, { error: "forbidden", message: "the key of this request does not allow it" });
    }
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
        const want = wanted(deployment);
        // What the shards would be given: a list the runtime does not
        // take is not written.
        if (want.resources !== null) {
          const result = await env.SHARD.get(env.SHARD.idFromName("~modules")).takes(given(want.resources).input);
          if (result < 0) throw new Refused(400, `the resources are not a list the runtime takes (contract 09 §2.1): ${result}`);
        }
        // And modules that are no release (two of one name) are not
        // written as the release of the deployment, which every shard
        // would be told and none could come to.
        if (want.modules.length > 0) {
          const checked = await env.SHARD.get(env.SHARD.idFromName("~modules")).releasable(want.modules);
          if (checked.result < 0) throw new Refused(422, `the modules are no release: ${checked.error ?? checked.result} ${checked.identity ?? ""}`);
        }
        return answer(200, { registry: await write(env.REGISTRY, want, env.VERSION.id) });
      } catch (error) {
        if (error instanceof Refused) return answer(error.status, { error: error.message });
        return answer(500, { error: said(error) });
      }
    }
    if (url.pathname === "/releases" && (request.method === "GET" || request.method === "POST")) {
      try {
        if (request.method === "GET") {
          const registry = await registered(env.REGISTRY);
          return answer(200, { release: registry?.release ?? 0, releases: await releases(env.REGISTRY) });
        }
        const { modules: named, ...rest } = (await json(request, 1 << 16)) ?? {};
        if (
          Object.keys(rest).length > 0 ||
          !Array.isArray(named) ||
          named.length === 0 ||
          named.length > RELEASE_MODULES ||
          !named.every((identity): identity is string => typeof identity === "string" && /^[0-9a-f]{64}$/.test(identity)) ||
          new Set(named).size !== named.length
        ) {
          return answer(400, { error: `a release is {"modules": […]}: the identities of 1 to ${RELEASE_MODULES} modules in hex, each once` });
        }
        // What a shard would be told: modules that are no release, two
        // of one name among them, are not registered.
        const checked = await env.SHARD.get(env.SHARD.idFromName("~modules")).releasable(named);
        if (checked.result < 0) return answer(checked.error === "absent" ? 404 : 422, checked);
        return answer(200, await register(env.REGISTRY, named));
      } catch (error) {
        if (error instanceof Refused) return answer(error.status, { error: error.message });
        return answer(500, { error: said(error) });
      }
    }
    if (url.pathname === "/keys" && (request.method === "GET" || request.method === "POST")) {
      try {
        if (request.method === "GET") return answer(200, { keys: await keys(env.REGISTRY) });
        const { name, digest, rights, remove, ...rest } = ((await request.json().catch(() => null)) ?? {}) as Record<string, unknown>;
        if (Object.keys(rest).length > 0) return answer(400, { error: "a key is name, digest and rights, or name and remove" });
        if (remove === true) return answer(200, { removed: typeof name === "string" && (await unkeyed(env.REGISTRY, name)) });
        await keyed(env.REGISTRY, name, digest, rightsOf(rights));
        return answer(200, { key: name });
      } catch (error) {
        if (error instanceof Refused) return answer(error.status, { error: error.message });
        return answer(500, { error: said(error) });
      }
    }
    if (url.pathname === "/level" && (request.method === "GET" || request.method === "POST")) {
      try {
        if (request.method === "GET") return answer(200, { ...(await leveling(env.REGISTRY)), worker: BUILD });
        const { level, build, oldest, newest, wait_ms, keep: kept, ...rest } = ((await request.json().catch(() => null)) ?? {}) as Record<string, unknown>;
        if (Object.keys(rest).length > 0) return answer(400, { error: "a level, or a build with its oldest and newest, or a build and keep" });
        if (level !== undefined) return answer(200, { level: await raiseLevel(env.REGISTRY, level, BUILD) });
        if (kept === true) return answer(200, { kept: await keepBuild(env.REGISTRY, build, BUILD) });
        return answer(200, { built: await built(env.REGISTRY, build, oldest, newest, wait_ms) });
      } catch (error) {
        if (error instanceof Refused) return answer(error.status, { error: error.message });
        return answer(500, { error: said(error) });
      }
    }
    if (url.pathname === "/quotas" && (request.method === "GET" || request.method === "POST")) {
      const counter = env.QUOTAS.get(env.QUOTAS.idFromName(NAMESPACE));
      try {
        if (request.method === "GET") return answer(200, { quotas: await declaredQuotas(env.REGISTRY), ...(await counter.read()) });
        const { name, key: of, amount, remove, clear, end, ...rest } = ((await request.json().catch(() => null)) ?? {}) as Record<string, unknown>;
        if (Object.keys(rest).length > 0) return answer(400, { error: "a quota is name, amount and for one of a key its key, or name and remove" });
        // For a test: the counts forgotten, with what this isolate
        // holds of them, and the object of the counter ended.
        if (clear === true) {
          await counter.clear();
          holder.clear();
          return answer(200, { cleared: true });
        }
        if (end === true) {
          await counter.end().catch(() => undefined);
          return answer(200, { ended: true });
        }
        await limit(env.REGISTRY, name, of, remove === true ? null : amount);
        return answer(200, { quota: name });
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
        return await place(request, env.SHARD, env.REGISTRY, key, env.QUOTAS);
      } catch (error) {
        return answer(500, { error: said(error) });
      }
    }

    const looks = /^\/gateway\/(?:([^/]+)\/)?inspect$/.exec(url.pathname);
    if (looks !== null) {
      try {
        return await inspect(request, looks[1] ?? null, env.SHARD, env.REGISTRY, key, env.QUOTAS);
      } catch (error) {
        return answer(500, { error: said(error) });
      }
    }

    const gate = /^\/gateway\/([^/]+)\/(start|send|request)$/.exec(url.pathname);
    if (gate !== null) {
      try {
        return await gateway(request, gate[1]!, gate[2]!, env.SHARD, env.REGISTRY, key, env.QUOTAS);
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

    // Only a Container of a test, by the prefix `scripts/containers.mjs`
    // gives, or `scripts/handover.mjs` with the sandbox of its name.
    const held = /^\/vessel\/((?:vs|sb)-[A-Za-z0-9_-]{1,61})\/stop$/.exec(url.pathname);
    if (held !== null) {
      if (request.method !== "POST") return answer(405, { error: "POST" });
      try {
        return answer(200, await env.VESSEL.get(env.VESSEL.idFromName(held[1]!)).stop());
      } catch (error) {
        return answer(500, { error: said(error) });
      }
    }

    // Only the files of a sandbox of a test.
    const filed = /^\/files\/(sb-[A-Za-z0-9_-]{1,61})\/clear$/.exec(url.pathname);
    if (filed !== null) {
      if (request.method !== "POST") return answer(405, { error: "POST" });
      try {
        return answer(200, { cleared: await cleared(env.FILES, filed[1]!) });
      } catch (error) {
        return answer(500, { error: said(error) });
      }
    }

    // Only a sandbox of a test, by the prefix `scripts/sandbox.mjs` gives.
    const boxed = /^\/sandbox\/(sb-[A-Za-z0-9_-]{1,61})\/clear$/.exec(url.pathname);
    if (boxed !== null) {
      try {
        const sandbox = env.SANDBOX.get(env.SANDBOX.idFromName(boxed[1]!)) as unknown as { destroy(name: string): Promise<unknown> };
        return answer(200, { cleared: await sandbox.destroy(boxed[1]!) });
      } catch (error) {
        return answer(500, { error: said(error) });
      }
    }

    const stood = /^\/stand\/([A-Za-z0-9_-]{1,64})\/(troubles|clear)$/.exec(url.pathname);
    if (stood !== null) {
      const stand = env.STAND.get(env.STAND.idFromName(stood[1]!));
      try {
        if (stood[2] === "clear") {
          // The object ends with what it held.
          await stand.clear().catch(() => undefined);
          return answer(200, { cleared: true });
        }
        const troubles: unknown = await request.json().catch(() => null);
        if (!Array.isArray(troubles) || troubles.length > 64 || !troubles.every((trouble) => (TROUBLES as readonly unknown[]).includes(trouble))) {
          return answer(400, { error: `troubles are a list of ${TROUBLES.join(", ")}` });
        }
        await stand.troubles(troubles as Trouble[]);
        return answer(200, { troubles: troubles.length });
      } catch (error) {
        return answer(500, { error: said(error) });
      }
    }

    const asked = /^\/shard\/([a-z0-9_-]{1,64})\/((?:call|give)\/([a-z_]+)|request|settle|script|measure|fuse|watch|ring|mark|strain|tracing|trace|bloat|module|release|follow|retire|peers|deliver|network|bind|resources|mishaps|rows|end|clear)$/.exec(url.pathname);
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
      if (what === "release") {
        const { release, ...rest } = (await json(request, 1 << 10)) ?? {};
        if (Object.keys(rest).length > 0 || typeof release !== "number" || !Number.isSafeInteger(release) || release < 1 || release >= 2 ** 32) {
          return answer(400, { error: 'a release is {"release": NUMBER}, from 1' });
        }
        const named = await releaseOf(env.REGISTRY, release);
        if (named === null) return answer(404, { error: `no release ${release} is registered` });
        const given = await shard.release(release, named);
        return answer(given.error === "absent" ? 404 : given.result < 0 ? 422 : 200, { ...given, release, modules: named.length });
      }
      if (what === "follow") {
        const { release, end, ...rest } = (await json(request, 1 << 10)) ?? {};
        if (Object.keys(rest).length > 0 || typeof release !== "number" || !Number.isSafeInteger(release) || release < 1 || release >= 2 ** 32 || (end !== undefined && end !== "held" && end !== "declared")) {
          return answer(400, { error: 'to follow is {"release": NUMBER}, from 1; a test ends the object with "end": "held" or "declared"' });
        }
        return answer(200, await shard.follow(release, end));
      }
      if (what === "retire") return answer(200, await shard.retire(url.searchParams.get("rows") === "1"));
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
        // For a test: the release the sender would say it is of.
        const of = Number(url.searchParams.get("release") ?? 0);
        // A release alone: the level of a deployment is not a test's to say.
        return answer(200, await shard.deliver(batch, Number.isSafeInteger(of) && of > 0 && of < 2 ** 32 ? of : 0));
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
      if (what === "resources") {
        const registry = await registered(env.REGISTRY);
        if (registry === null) return answer(409, { error: "the deployment has no namespace yet" });
        const { input, bound } = given(registry.resources);
        return answer(200, { resources: registry.resources.length, ...(await shard.declare(input, bound)) });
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
      if (what === "tracing") {
        const asked = (await request.json().catch(() => null)) as { kinds?: unknown; only?: unknown } | null;
        const kinds = Array.isArray(asked?.kinds) ? asked.kinds : null;
        const only = asked?.only === undefined ? [] : Array.isArray(asked.only) ? asked.only : null;
        const known = (kind: unknown): kind is keyof typeof KINDS => typeof kind === "string" && Object.hasOwn(KINDS, kind);
        if (kinds === null || only === null || !kinds.every(known) || only.length > MAX_TRACED || !only.every((serial) => typeof serial === "string" && /^[1-9][0-9]{0,19}$/.test(serial) && BigInt(serial) < 1n << 64n)) {
          return answer(400, { error: `kinds are of ${Object.keys(KINDS).join(", ")}, and only is at most ${MAX_TRACED} serials of actors, as decimal strings` });
        }
        return answer(200, await shard.tracing(kinds.reduce((what, kind) => what | KINDS[kind], 0), (only as string[]).map(BigInt)));
      }
      if (what === "trace") return answer(200, await shard.trace());
      if (what === "strain") {
        const wait = Number(url.searchParams.get("wait"));
        const clear = Number(url.searchParams.get("clear"));
        const runnable = Number(url.searchParams.get("runnable"));
        if (!Number.isSafeInteger(wait) || !Number.isSafeInteger(clear) || !Number.isSafeInteger(runnable) || clear < 0 || wait < clear || runnable < 1) {
          return answer(400, { error: "wait and clear are whole numbers of milliseconds, clear from 0 up and wait no less, and runnable a whole number from 1 up" });
        }
        await shard.strain({ wait, clear, runnable });
        return answer(200, { wait, clear, runnable });
      }
      if (what === "mark") {
        const floor = Number(url.searchParams.get("floor"));
        const ratio = Number(url.searchParams.get("ratio"));
        const ceiling = Number(url.searchParams.get("ceiling") ?? MARK.ceiling);
        if (!Number.isSafeInteger(floor) || floor < 0 || !(ratio > 0) || !Number.isSafeInteger(ceiling) || ceiling < floor) {
          return answer(400, { error: "floor and ceiling must be whole numbers from 0 up, ceiling no less than floor, and ratio more than 0" });
        }
        await shard.mark({ floor, ratio, ceiling });
        return answer(200, { floor, ratio, ceiling });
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

/** The body of a request as an object of JSON, of `most` bytes at
 *  most; null for a body that is none. */
async function json(request: Request, most: number): Promise<Record<string, unknown> | null> {
  const bytes = await body(request, most);
  if (bytes === null) return null;
  try {
    const value: unknown = JSON.parse(new TextDecoder("utf-8", { fatal: true }).decode(bytes));
    return typeof value === "object" && value !== null && !Array.isArray(value) ? (value as Record<string, unknown>) : null;
  } catch {
    return null;
  }
}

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

/** The key whose secret the request carries as its bearer token
 *  (contract 09 §8); null if it carries none. The token of the
 *  deployment is the key that may do everything, and the others are
 *  found in the registry by the SHA-256 of their secrets. The address
 *  of a Worker is public and a shard costs what it writes, so nothing is
 *  answered without a key; a deployment without the secret answers
 *  nobody. */
async function allowed(request: Request, env: Env): Promise<Key | null> {
  if (!env.RUNTIME_TOKEN) return null;
  const given = request.headers.get("Authorization") ?? "";
  const digest = (text: string): Promise<ArrayBuffer> => crypto.subtle.digest("SHA-256", new TextEncoder().encode(text));
  const [mine, theirs] = await Promise.all([digest(`Bearer ${env.RUNTIME_TOKEN}`), digest(given)]);
  if (crypto.subtle.timingSafeEqual(mine, theirs)) return { name: "admin", rights: { admin: true } };
  // A secret of a key is long and random, or its digest says it.
  const secret = /^Bearer ([\x21-\x7e]{32,512})$/.exec(given)?.[1];
  return secret === undefined ? null : keyOf(env.REGISTRY, hex(new Uint8Array(await digest(secret))));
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
