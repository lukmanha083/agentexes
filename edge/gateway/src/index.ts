import { link } from "./link";
import { Refused, register, revoke } from "./registry";

/** Whether the request carries the secret that registers devices. */
async function allowed(request: Request, token: string | undefined): Promise<boolean> {
  if (!token) return false;
  const digest = (text: string) => crypto.subtle.digest("SHA-256", new TextEncoder().encode(text));
  const [given, right] = await Promise.all([digest(request.headers.get("Authorization") ?? ""), digest(`Bearer ${token}`)]);
  return crypto.subtle.timingSafeEqual(given, right);
}

/** `POST /v1/devices` registers a device, `POST /v1/devices/ID/revoke`
 *  has it not be heard any more. */
async function devices(request: Request, env: Env, id: string | undefined): Promise<Response> {
  if (!(await allowed(request, env.TOKEN))) return Response.json({ error: "no" }, { status: 401 });
  try {
    if (id !== undefined) {
      await revoke(env, id);
      return Response.json({});
    }
    const asked: unknown = await request.json().catch(() => null);
    if (typeof asked !== "object" || asked === null) throw new Refused(400, "the body is not a JSON object");
    return Response.json(await register(env, asked as Record<string, unknown>));
  } catch (error) {
    if (error instanceof Refused) return Response.json({ error: error.message }, { status: error.status });
    throw error;
  }
}

export default {
  async fetch(request, env) {
    const { pathname } = new URL(request.url);
    const path = /^\/v1\/devices(?:\/([0-9a-f]{32})\/revoke)?$/.exec(pathname);
    try {
      if (request.method !== "POST") return new Response(null, { status: 404 });
      if (pathname === "/v1/link") return await link(request, env);
      if (path !== null) return await devices(request, env, path[1]);
      return new Response(null, { status: 404 });
    } catch (error) {
      // Nothing is acknowledged, so a device sends it again.
      console.error(error);
      return new Response(null, { status: 503 });
    }
  },
} satisfies ExportedHandler<Env>;
