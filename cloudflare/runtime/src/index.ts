import { COUNTS, GIVES, TAKES } from "./module";

export { Shard } from "./shard";

const CALLS: readonly string[] = [...TAKES, ...GIVES, ...COUNTS];

/** The door of the Worker until the gateway is there (specification
 *  §10.3): each request is one call of the boundary of contract 07 to
 *  the shard it names, with the bytes of the input as its body, and is
 *  answered with what the call gave and what it cost.
 *
 *    GET  /                          what this deployment is
 *    POST /check                     the checks of a store, in a new object
 *    POST /shard/NAME/call/EXPORT    one export; `?now=` for `advance`
 *    POST /shard/NAME/rest           slices until it rests; `?now=`, `?slices=`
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

    const asked = /^\/shard\/([a-z0-9_-]{1,64})\/(call\/([a-z_]+)|rest|rows|end|clear)$/.exec(url.pathname);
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
      if (what === "rest") {
        const now = Number(url.searchParams.get("now") ?? "0");
        const slices = Number(url.searchParams.get("slices") ?? "100000");
        if (![now, slices].every((given) => Number.isSafeInteger(given) && given >= 0)) {
          return answer(400, { error: "now and slices must be whole numbers from 0 up" });
        }
        const { output, ...rest } = await shard.rest(now, slices);
        return answer(200, { ...rest, output: hex(output), memory_bytes: await shard.memory_bytes() });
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

function hex(bytes: Uint8Array): string {
  return [...bytes].map((byte) => byte.toString(16).padStart(2, "0")).join("");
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
