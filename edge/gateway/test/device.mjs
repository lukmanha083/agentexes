// A device as the contracts describe it, for the tests and the bench. It
// shares no code with the gateway.

const bytes = (...parts) => {
  const out = new Uint8Array(parts.reduce((n, part) => n + part.length, 0));
  let at = 0;
  for (const part of parts) {
    out.set(part, at);
    at += part.length;
  }
  return out;
};

function head(major, n) {
  const top = major << 5;
  if (n < 24) return Uint8Array.of(top | n);
  const [info, size] = n < 2 ** 8 ? [24, 1] : n < 2 ** 16 ? [25, 2] : n < 2 ** 32 ? [26, 4] : [27, 8];
  const out = new Uint8Array(1 + size);
  out[0] = top | info;
  for (let i = size, rest = BigInt(n); i > 0; i -= 1, rest >>= 8n) out[i] = Number(rest & 255n);
  return out;
}

const compare = (a, b) => {
  for (let i = 0; i < Math.min(a.length, b.length); i += 1) if (a[i] !== b[i]) return a[i] - b[i];
  return a.length - b.length;
};

/** The deterministic CBOR of whole numbers, texts, bytes, bools, arrays, and
 *  objects or Maps. */
export function encode(value) {
  if (typeof value === "number") return value < 0 ? head(1, -1 - value) : head(0, value);
  if (typeof value === "boolean") return Uint8Array.of(value ? 0xf5 : 0xf4);
  if (typeof value === "string") {
    const text = new TextEncoder().encode(value);
    return bytes(head(3, text.length), text);
  }
  if (value instanceof Uint8Array) return bytes(head(2, value.length), value);
  if (Array.isArray(value)) return bytes(head(4, value.length), ...value.map(encode));
  const entries = (value instanceof Map ? [...value] : Object.entries(value)).map(([k, v]) => [encode(k), encode(v)]);
  entries.sort(([a], [b]) => compare(a, b));
  return bytes(head(5, entries.length), ...entries.flat());
}

/** What `encode` writes, read again; maps as objects. */
export function decode(all) {
  let at = 0;
  const one = () => {
    const first = all[at++];
    const [major, info] = [first >> 5, first & 31];
    if (major === 7) return info === 21;
    let n = info;
    if (info >= 24) {
      n = 0;
      for (let left = 1 << (info - 24); left > 0; left -= 1) n = n * 256 + all[at++];
    }
    if (major === 0) return n;
    if (major === 1) return -1 - n;
    if (major === 2 || major === 3) {
      const part = all.slice(at, (at += n));
      return major === 2 ? part : new TextDecoder().decode(part);
    }
    if (major === 4) return Array.from({ length: n }, one);
    return Object.fromEntries(Array.from({ length: n }, () => [one(), one()]));
  };
  const value = one();
  if (at !== all.length) throw new Error("bytes are left");
  return value;
}

const same = (a, b) => compare(a, b) === 0;
const sha256 = async (data) => new Uint8Array(await crypto.subtle.digest("SHA-256", data));
const header = (type, kid) => encode(new Map([[1, -8], [3, type], [4, kid]]));
const toSign = (protectedHeader, payload) => encode(["Signature1", protectedHeader, new Uint8Array(), payload]);

/** The rows of some channels as a batch (contract C6 §6.5.1): `values` has
 *  the whole numbers of each channel, `e` their decimals. */
export function batch(t, dt, values, e = 2) {
  const s = values.map((all, c) => ({ c, e, d: all.map((v, i) => (i === 0 ? v : v - all[i - 1])) }));
  return encode({ v: 1, t, n: values[0].length, dt, s });
}

export class Device {
  constructor(id, keys, server) {
    this.id = id;
    this.keys = keys;
    this.server = server;
    this.ctr = 0;
    this.seq = 0;
    /** Messages that were not acknowledged. */
    this.kept = [];
  }

  static async make(server) {
    const keys = await crypto.subtle.generateKey("Ed25519", true, ["sign", "verify"]);
    return new Device(crypto.getRandomValues(new Uint8Array(16)), keys, server);
  }

  async registration(site, hint) {
    const key = new Uint8Array(await crypto.subtle.exportKey("raw", this.keys.publicKey));
    return { id: this.id.toHex(), public_key: key.toHex(), site, ...(hint && { hint }) };
  }

  publish(topic, payload) {
    this.kept.push([(this.seq += 1), topic, payload, 0]);
  }

  document() {
    return {
      v: 1,
      device: this.id,
      ctr: (this.ctr += 1),
      fw: { version: "0.1.0", seq: 1, pending: false },
      state_hash: new Uint8Array(32),
      events: [],
      up: this.kept,
      down_ack: 0,
      wake: "interval",
    };
  }

  /** The envelope of a request; `but` is what a wrong one has otherwise. */
  async request(but = {}) {
    const { kid = this.id.subarray(0, 8), type = "edge-link-req", key = this.keys.privateKey, document = this.document() } = but;
    const [first, payload] = [header(type, kid), encode(document)];
    const signature = new Uint8Array(await crypto.subtle.sign("Ed25519", key, toSign(first, payload)));
    return encode([first, {}, payload, signature]);
  }

  /** Reads the response to `request` and drops what it acknowledges. Throws
   *  if it is not the server's, or answers another request. */
  async take(request, response) {
    const [first, open, payload, signature] = decode(response);
    const kid = (await sha256(this.server)).subarray(0, 8);
    if (!same(first, header("edge-link-res", kid)) || Object.keys(open).length > 0) throw new Error("not a response of the server");
    const key = await crypto.subtle.importKey("raw", this.server, "Ed25519", false, ["verify"]);
    if (!(await crypto.subtle.verify("Ed25519", key, signature, toSign(first, payload)))) throw new Error("not signed by the server");
    const told = decode(payload);
    if (!same(told.req_hash, await sha256(request))) throw new Error("the answer to another request");
    this.kept = this.kept.filter(([seq]) => !(seq <= told.up_ack));
    return told;
  }
}
