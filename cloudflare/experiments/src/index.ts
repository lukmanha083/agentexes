import { DurableObject } from "cloudflare:workers";
import { BadParam, type Measured, type Params, type Result } from "./experiment";
import { all, experiment } from "./experiments";

/** The object an experiment runs in. One is made for each run, so that no
 *  run finds what another left, and its storage is deleted when the run is
 *  over, whether it ended well or not. */
export class Lab extends DurableObject<Env> {
  async run(name: string, params: Params): Promise<Measured> {
    const asked = experiment(name);
    if (asked === undefined) throw new BadParam(`no experiment ${name}`);
    try {
      return await asked.run(this.ctx, params);
    } finally {
      await this.ctx.storage.deleteAll();
    }
  }
}

export default {
  async fetch(request, env): Promise<Response> {
    if (!(await allowed(request, env))) return answer(401, { error: "not allowed" });

    const url = new URL(request.url);
    if (request.method === "GET" && url.pathname === "/") {
      const list = all().map(([name, { fact, about }]) => ({ name, fact, about }));
      return answer(200, list);
    }

    const name = /^\/run\/([a-z0-9_-]+)$/.exec(url.pathname)?.[1];
    if (request.method !== "POST" || name === undefined) return answer(404, { error: "POST /run/NAME" });
    const asked = experiment(name);
    if (asked === undefined) return answer(404, { error: `no experiment ${name}` });

    const params: Params = Object.fromEntries(url.searchParams);
    const ran_at = new Date().toISOString();
    const lab = env.LAB.get(env.LAB.newUniqueId());
    try {
      const measured = await lab.run(name, params);
      const result: Result = {
        experiment: name,
        fact: asked.fact,
        about: asked.about,
        ran_at,
        compatibility_date: env.COMPATIBILITY_DATE,
        version: env.VERSION.id,
        params,
        measured,
      };
      return answer(200, result);
    } catch (error) {
      // An error of the object arrives here as a copy of it, without its
      // class: a bad parameter is known by what it says.
      const said = error instanceof Error ? error.message : String(error);
      return answer(/must be a whole number|no experiment/.test(said) ? 400 : 500, { error: said });
    }
  },
} satisfies ExportedHandler<Env>;

/** Whether the request carries the token of this deployment. The address of
 *  a Worker is public and an experiment costs what it writes, so nothing is
 *  answered without it; a deployment without the secret answers nobody. */
async function allowed(request: Request, env: Env): Promise<boolean> {
  if (!env.LAB_TOKEN) return false;
  const given = request.headers.get("Authorization") ?? "";
  const [mine, theirs] = await Promise.all(
    [`Bearer ${env.LAB_TOKEN}`, given].map((text) =>
      crypto.subtle.digest("SHA-256", new TextEncoder().encode(text)),
    ),
  );
  return crypto.subtle.timingSafeEqual(mine!, theirs!);
}

function answer(status: number, body: unknown): Response {
  return new Response(`${JSON.stringify(body, null, 2)}\n`, {
    status,
    headers: { "Content-Type": "application/json; charset=utf-8" },
  });
}
