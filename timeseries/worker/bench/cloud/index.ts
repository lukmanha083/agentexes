// The door of the database, and beside it calls of an object timed by the
// Worker: the measurement of timeseries/research.md §11.
// `scripts/cloud.mjs` asks it.

import door from "../../src/index";
import { Site as Database } from "../../src/site";

const colo = async () => /colo=(\w+)/.exec(await (await fetch("https://www.cloudflare.com/cdn-cgi/trace")).text())?.[1];

export class Site extends Database {
  nothing(): void {}

  /** Where the object is. */
  where() {
    return colo();
  }

  /** Has the object lose its memory. */
  end(): void {
    this.ctx.abort("ended by the measurement");
  }
}

interface Env {
  SITE: DurableObjectNamespace<Site>;
  TOKEN: string;
}

type Call =
  | { call: "nothing" | "where" | "end" }
  | { call: "read"; args: [source: number, channel: number, from: number, to: number] }
  | { call: "batch"; source: number; hex: string };

const does = (site: DurableObjectStub<Site>, call: Call): Promise<unknown> => {
  if (call.call === "read") return site.read(...call.args);
  if (call.call === "batch") return site.batch(call.source, Uint8Array.from(call.hex.match(/../g)!, (byte) => parseInt(byte, 16)));
  return site[call.call]();
};

export default {
  async fetch(request, env) {
    const { pathname } = new URL(request.url);
    // The door has nothing under this path, and says first who is let in.
    const said = await door.fetch!(request as never, env as never);
    if (pathname !== "/measure" || said.status === 401) return said;
    const { name, hint, calls } = await request.json<{ name?: string; hint?: DurableObjectLocationHint; calls?: Call[] }>();
    if (name === undefined || calls === undefined) return Response.json({ colo: request.cf?.colo });
    const took: number[] = [];
    let last: unknown;
    for (const call of calls) {
      // A new stub each time, as one is broken by the end of its object.
      const site = env.SITE.getByName(name, { locationHint: hint });
      // The clock of a Worker goes on when an answer comes in.
      const start = Date.now();
      last = await does(site, call).catch(String);
      took.push(Date.now() - start);
    }
    return Response.json({ took, last });
  },
} satisfies ExportedHandler<Env>;
