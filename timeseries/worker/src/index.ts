import { Channel, Keep, Reading, Step } from "./site";

export { Site } from "./site";

/** The largest body: some 40,000 readings. */
const BODY = 1 << 20;

/** The largest batch: the largest request of a device (contract C6 §1). */
const BATCH = 1 << 16;

const json = (body: unknown, status = 200) => Response.json(body, { status });
const wrong = (error: string, status = 400) => json({ error }, status);

async function allowed(request: Request, token: string | undefined): Promise<boolean> {
  if (!token) return false;
  const digest = (text: string) => crypto.subtle.digest("SHA-256", new TextEncoder().encode(text));
  const [given, right] = await Promise.all([digest(request.headers.get("Authorization") ?? ""), digest(`Bearer ${token}`)]);
  return crypto.subtle.timingSafeEqual(given, right);
}

const isReading = (r: unknown): r is Reading => Array.isArray(r) && r.length === 2 && r.every((n) => typeof n === "number");

const isChannel = (c: Partial<Channel> | null): c is Channel =>
  typeof c?.channel === "number" && Array.isArray(c.readings) && c.readings.every(isReading);

/** The number of a parameter, or NaN, which the object refuses. */
const number = (query: URLSearchParams, name: string) => Number(query.get(name) || NaN);

/** `/sites/NAME/readings`, `batch`, `summaries`, `series` and `keep`. */
async function answer(request: Request, env: Env): Promise<Response> {
  const { pathname, searchParams: query } = new URL(request.url);
  const [, name, what] = /^\/sites\/([\w.-]{1,64})\/(\w+)$/.exec(pathname) ?? [];
  if (name === undefined) return wrong("not found", 404);
  const site = env.SITE.getByName(name);
  const series = [number(query, "source"), number(query, "channel")] as const;
  const range = [number(query, "from"), number(query, "to")] as const;

  switch (`${request.method} ${what}`) {
    case "GET readings":
      return json(await site.read(...series, ...range, query.has("limit") ? number(query, "limit") : undefined));
    case "GET summaries":
      return json({ summaries: await site.summaries(...series, query.get("step") as Step, ...range) });
    case "GET series":
      return json({ series: await site.series() });
    case "POST readings":
    case "POST batch":
    case "PUT keep":
      break;
    default:
      return wrong("not found", 404);
  }

  const most = what === "batch" ? BATCH : BODY;
  const length = request.headers.get("Content-Length");
  if (length === null) return wrong("a body says its length", 411);
  if (!(Number(length) <= most)) return wrong(`a body is of ${most} bytes at most`, 413);
  if (what === "batch") {
    const done = await site.batch(series[0], await request.bytes());
    return json(done, "wrong" in done ? 400 : 200);
  }
  let body: { source?: unknown; channels?: unknown } | null;
  try {
    body = await request.json();
  } catch {
    return wrong("the body is not JSON");
  }
  if (typeof body !== "object" || body === null) return wrong("the body is not an object");
  if (what === "keep") {
    await site.keep(body as Keep);
    return json({});
  }
  const { source, channels } = body;
  if (typeof source !== "number" || !Array.isArray(channels) || !channels.every(isChannel)) {
    return wrong("a body is {source, channels: [{channel, readings: [[t, v], …]}, …]}");
  }
  return json(await site.write(source, channels));
}

export default {
  async fetch(request, env) {
    if (!(await allowed(request, env.TOKEN))) return wrong("no", 401);
    try {
      return await answer(request, env);
    } catch (error) {
      // What crosses from an object keeps the name of its class in its text.
      const text = String(error);
      if (/\bRefused\b/.test(text)) return wrong(text);
      console.error(error);
      return wrong("the database failed", 500);
    }
  },
} satisfies ExportedHandler<Env>;
