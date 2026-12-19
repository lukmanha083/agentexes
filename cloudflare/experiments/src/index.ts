import { DurableObject } from "cloudflare:workers";
import { ALARM_OF, BadParam, deployed, type Measured, type Params, type Result, said } from "./experiment";
import { all, experiment } from "./experiments";

/** The object an experiment runs in. One is made for each run, so that no
 *  run finds what another left. The Worker deletes its storage when the
 *  run is over, whether it ended well or not (`clear`). */
export class Lab extends DurableObject<Env> {
  constructor(state: DurableObjectState, env: Env) {
    super(state, env);
    deployed.version = env.VERSION.id;
  }

  async run(name: string, params: Params): Promise<Measured> {
    const run = experiment(name)?.run;
    if (run === undefined) throw new BadParam(`no experiment ${name}`);
    return run(this.ctx, params, this.env);
  }

  /** One step of an experiment that the Worker drives. What it leaves is
   *  there for the next step, until `clear`. */
  async step(name: string, step: string, params: Params): Promise<Measured> {
    const asked = experiment(name)?.steps?.[step];
    if (asked === undefined) throw new BadParam(`no experiment ${name} with a step ${step}`);
    return asked(this.ctx, params, this.env);
  }

  /** The alarm of the object, given to the experiment that armed it. */
  async alarm(info?: AlarmInvocationInfo): Promise<void> {
    const name = await this.ctx.storage.get<string>(ALARM_OF);
    if (name !== undefined) await experiment(name)?.alarm?.(this.ctx, info?.retryCount ?? 0);
  }

  async clear(): Promise<void> {
    await this.ctx.storage.deleteAlarm();
    await this.ctx.storage.deleteAll();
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

    // What a run left behind when its object was ended before it could
    // delete its storage: asked for by the object's id, which the failed
    // run answered with.
    const left = /^\/clear\/([0-9a-f]{64})$/.exec(url.pathname)?.[1];
    if (request.method === "POST" && left !== undefined) {
      await env.LAB.get(env.LAB.idFromString(left)).clear();
      return answer(200, { cleared: left });
    }

    const name = /^\/run\/([a-z0-9_-]+)$/.exec(url.pathname)?.[1];
    if (request.method !== "POST" || name === undefined) return answer(404, { error: "POST /run/NAME" });
    const asked = experiment(name);
    if (asked === undefined) return answer(404, { error: `no experiment ${name}` });

    const params: Params = Object.fromEntries(url.searchParams);
    const id = env.LAB.newUniqueId();
    const result: Result = {
      experiment: name,
      fact: asked.fact,
      about: asked.about,
      ran_at: new Date().toISOString(),
      compatibility_date: env.COMPATIBILITY_DATE,
      version: env.VERSION.id,
      params,
    };
    try {
      // A step may end the object on purpose: each is asked of a stub of
      // its own, since a stub whose object broke stays broken.
      result.measured =
        asked.drive === undefined
          ? await env.LAB.get(id).run(name, params)
          : await asked.drive((step, given = {}) => env.LAB.get(id).step(name, step, given), params);
    } catch (error) {
      result.error = said(error);
    }
    try {
      // Apart from the run, so that a deletion that fails takes nothing
      // from what the run found or failed with.
      await env.LAB.get(id).clear();
    } catch (error) {
      result.not_cleared = said(error);
    }
    if (result.error === undefined && result.not_cleared === undefined) return answer(200, result);
    result.object = id.toString();
    // An error of the object arrives here as a copy of it, without its
    // class: a bad parameter is known by what it says.
    const asking = /must be (a whole number|one of)|no experiment/.test(result.error ?? "");
    return answer(asking ? 400 : 500, result);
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
