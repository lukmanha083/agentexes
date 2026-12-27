import { envelope, Malformed, type Message, messages, response, type Told } from "./module";
import { type Device, deviceOf, siteOf } from "./registry";

/** The largest request (contract C6 §1). */
const REQUEST = 1 << 16;
/** The most messages of one request that are dealt with. */
const MOST = 64;

/** Codes of the contracts (docs/edge/contracts/README.md). */
const INVALID_ARGUMENT = 2;
const NOT_SUPPORTED = 9;

const isTelemetry = (topic: string) => topic === "telemetry" || topic.startsWith("telemetry/");

/** The body, or null once it is more than `most` bytes: the rest is not read. */
async function body(request: Request, most: number): Promise<Uint8Array | null> {
  const parts: Uint8Array[] = [];
  let length = 0;
  for await (const part of request.body ?? []) {
    length += part.length;
    if (length > most) return null;
    parts.push(part);
  }
  const all = new Uint8Array(length);
  let at = 0;
  for (const part of parts) {
    all.set(part, at);
    at += part.length;
  }
  return all;
}

interface Signer {
  key: CryptoKey;
  kid: Uint8Array;
}

let signer: Signer | null = null;

/** The server's key, and the first 8 bytes of the SHA-256 of its public
 *  half, by which a device finds it (contract C5 §3.2). */
async function signerOf(seed: string | undefined): Promise<Signer> {
  if (!/^[0-9a-f]{64}$/.test(seed ?? "")) throw new Error("SERVER_KEY is not set: 64 digits of hex");
  // A private key is taken as PKCS #8 (RFC 8410 §7).
  const pkcs8 = Uint8Array.fromHex(`302e020100300506032b657004220420${seed}`);
  const key = await crypto.subtle.importKey("pkcs8", pkcs8, "Ed25519", true, ["sign"]);
  const { x } = (await crypto.subtle.exportKey("jwk", key)) as JsonWebKey;
  const digest = await crypto.subtle.digest("SHA-256", Uint8Array.fromBase64(x!, { alphabet: "base64url" }));
  return { key, kid: new Uint8Array(digest, 0, 8) };
}

type Done = Pick<Told, "up_ack" | "error">;

/** Gives the telemetry to the site, in its order. Whatever is acknowledged is
 *  stored. A message that is something else is not acknowledged, and so
 *  nothing after it, but the telemetry after it is stored: it comes again
 *  and changes nothing then. */
async function store(env: Env, id: string, device: Device, all: Message[]): Promise<Done> {
  const site = siteOf(env, device.site, device.hint);
  let up_ack: bigint | null = null;
  let error: Done["error"] = null;
  let held: Done["error"] = null;
  for (const { seq, topic, payload } of all.slice(0, MOST)) {
    if (!isTelemetry(topic)) {
      held ??= [NOT_SUPPORTED, `message ${seq}: only telemetry is taken yet`];
      continue;
    }
    const told = await site.batch(device.source, payload);
    // It would be as wrong the next time: the device is to drop it.
    const wrong = "wrong" in told ? told.wrong : told.old + told.wrong_time > 0 ? `${told.old} old, ${told.wrong_time} of a wrong time` : null;
    if (wrong !== null) {
      error = [INVALID_ARGUMENT, `message ${seq}: ${wrong}`];
      console.warn({ device: id, seq: String(seq), topic, wrong });
    }
    if (held === null) up_ack = seq;
  }
  return { up_ack, error: held ?? error };
}

/** `POST /v1/link`: a sync of a device (docs/edge/gateway.md §4). */
export async function link(request: Request, env: Env): Promise<Response> {
  const sent = await body(request, REQUEST);
  if (sent === null) return new Response(null, { status: 413 });
  let from;
  try {
    from = envelope(sent);
  } catch (error) {
    if (error instanceof Malformed) return new Response(null, { status: 400 });
    throw error;
  }
  const id = from.device.toHex();
  const device = await deviceOf(env, id);
  if (device === null || !(await crypto.subtle.verify("Ed25519", device.key, from.signature, from.signed))) {
    return new Response(null, { status: 403 });
  }

  let done: Done;
  try {
    done = await store(env, id, device, messages(sent));
  } catch (error) {
    if (!(error instanceof Malformed)) throw error;
    done = { up_ack: null, error: [INVALID_ARGUMENT, "not a request of version 1"] };
  }
  const { key, kid } = (signer ??= await signerOf(env.SERVER_KEY));
  const req_hash = new Uint8Array(await crypto.subtle.digest("SHA-256", sent));
  const answer = response({ req_hash, kid, now: Date.now(), ...done });
  const signature = new Uint8Array(await crypto.subtle.sign("Ed25519", key, answer.signed));
  answer.envelope.set(signature, answer.envelope.length - signature.length);
  return new Response(answer.envelope, { headers: { "Content-Type": "application/cose" } });
}
