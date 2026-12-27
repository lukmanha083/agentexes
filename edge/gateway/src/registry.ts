import type { Site } from "../../../timeseries/worker/src/site";

/** The register of devices and sites, in D1 (docs/edge/gateway.md §3). */

/** Where an object may be asked to be made. */
const HINTS: readonly string[] = ["wnam", "enam", "sam", "weur", "eeur", "apac", "apac-ne", "apac-se", "oc", "afr", "me"] satisfies DurableObjectLocationHint[];

/** How long a device that was looked up is not looked up again. */
export const REMEMBERED = 60_000;
/** The most devices that are remembered. */
const MOST = 10_000;

export interface Device {
  key: CryptoKey;
  site: string;
  hint: DurableObjectLocationHint;
  source: number;
}

/** What someone asked of the register cannot be done. */
export class Refused extends Error {
  constructor(
    readonly status: number,
    message: string,
  ) {
    super(message);
  }
}

export const siteOf = (env: Env, name: string, hint: DurableObjectLocationHint) =>
  (env.SITE as unknown as DurableObjectNamespace<Site>).getByName(name, { locationHint: hint });

const remembered = new Map<string, { device: Device; until: number }>();

/** A device that is registered and not revoked, or null. One that is not
 *  there is asked for again each time, so that it is heard as soon as it is
 *  registered. */
export async function deviceOf(env: Env, id: string): Promise<Device | null> {
  const known = remembered.get(id);
  if (known !== undefined && Date.now() < known.until) return known.device;
  remembered.delete(id);
  const row = await env.DEVICES.prepare(
    "SELECT public_key, site, source, hint FROM devices JOIN sites ON sites.name = devices.site WHERE id = ? AND revoked = 0",
  )
    .bind(id)
    .first<{ public_key: string; site: string; source: number; hint: DurableObjectLocationHint }>();
  if (row === null) return null;
  const { public_key, ...rest } = row;
  const device = { ...rest, key: await publicKey(public_key) };
  if (remembered.size >= MOST) remembered.clear();
  remembered.set(id, { device, until: Date.now() + REMEMBERED });
  return device;
}

const publicKey = (hex: string) => crypto.subtle.importKey("raw", Uint8Array.fromHex(hex), "Ed25519", false, ["verify"]);

/** Registers a device, and makes the object of its site where the site is
 *  to be. The same again gives the same answer. */
export async function register(env: Env, asked: Record<string, unknown>): Promise<{ site: string; source: number; place: string | null }> {
  const { id, public_key, site, hint, ...rest } = asked;
  if (typeof id !== "string" || !/^[0-9a-f]{32}$/.test(id)) throw new Refused(400, "id is 32 digits of hex");
  if (typeof public_key !== "string" || !/^[0-9a-f]{64}$/.test(public_key)) throw new Refused(400, "public_key is 64 digits of hex");
  if (typeof site !== "string" || !/^[\w.-]{1,64}$/.test(site)) throw new Refused(400, "site is 1 to 64 letters, digits, _, . and -");
  if (hint !== undefined && !HINTS.includes(hint as string)) throw new Refused(400, `hint is one of ${HINTS.join(", ")}`);
  if (Object.keys(rest).length > 0) throw new Refused(400, "a device is id, public_key, site and hint");
  // One that is no point of the curve could never sign.
  await publicKey(public_key).catch(() => {
    throw new Refused(400, "public_key is not an Ed25519 key");
  });

  const db = env.DEVICES;
  const before = await db.prepare("SELECT public_key, site, revoked FROM devices WHERE id = ?").bind(id).first<{ public_key: string; site: string; revoked: number }>();
  if (before !== null && (before.public_key !== public_key || before.site !== site)) throw new Refused(409, "the device is registered with another key or site");
  if (before?.revoked) throw new Refused(409, "the device is revoked");
  if (hint !== undefined) await db.prepare("INSERT INTO sites VALUES (?, ?) ON CONFLICT DO NOTHING").bind(site, hint).run();
  const place = await db.prepare("SELECT hint FROM sites WHERE name = ?").bind(site).first<DurableObjectLocationHint>("hint");
  if (place === null) throw new Refused(400, "a new site needs a hint");
  if (hint !== undefined && hint !== place) throw new Refused(409, `the site was made with the hint ${place}, and does not move`);

  // Its first call makes the object.
  const where = await siteOf(env, site, place).where();
  if (before === null) {
    // One statement, so that two devices at once do not get one number.
    await db
      .prepare(
        "INSERT INTO devices (id, public_key, site, source) SELECT ?1, ?2, ?3, coalesce(max(source) + 1, 0) FROM devices WHERE site = ?3 ON CONFLICT (id) DO NOTHING",
      )
      .bind(id, public_key, site)
      .run()
      .catch((error: unknown) => {
        throw /CHECK/.test(String(error)) ? new Refused(409, "the site has as many devices as it can") : error;
      });
  }
  const now = await db.prepare("SELECT public_key, site, source FROM devices WHERE id = ?").bind(id).first<{ public_key: string; site: string; source: number }>();
  // Another registration of the same id may have come between.
  if (now?.public_key !== public_key || now.site !== site) throw new Refused(409, "the device is registered with another key or site");
  return { site, source: now.source, place: where };
}

/** Has a device not be heard any more, `REMEMBERED` from now at the latest. */
export async function revoke(env: Env, id: string): Promise<void> {
  const { meta } = await env.DEVICES.prepare("UPDATE devices SET revoked = 1 WHERE id = ?").bind(id).run();
  if (meta.changes === 0) throw new Refused(404, "no such device");
  remembered.delete(id);
}
