import { COMMON } from "./spaces";
import { Rejected, type Sql } from "./sql";

// A token opens one tenant, for one actor, in the spaces and with the methods it names.
// Its rights are kept in the shard, so that it can be revoked; the token has
// a signature over the shard, so that a false one is refused before any shard
// is woken, and one of another tenant is a false one.

export type Reads = "granted" | "all";

export interface TokenInput {
  /** What it is for, for whoever reads the list. */
  name: string;
  /** Whom it acts for: every action is theirs, whatever the caller says. "*" lets the caller say, for a server that knows its users. */
  actor: string;
  /** Default: those that go through the gate, and the reads. */
  methods?: string[];
  /**
   * `granted`: what the policies for "read" let the actor read; `all`: all of
   * the tenant. Default: `granted`, or `all` for the actor "*".
   */
  reads?: Reads;
  /** The spaces it opens, by name or by how the name begins: "user:ana", "user:*". "common" is the common memory. Default: that alone. */
  spaces?: string[];
  /** Default: it holds until it is revoked. */
  expiresAt?: number;
}

export interface TokenInfo {
  id: string;
  name: string;
  actor: string;
  methods: string[];
  reads: Reads;
  spaces: string[];
  createdAt: number;
  expiresAt: number | null;
  revokedAt: number | null;
}

interface Row {
  id: string;
  name: string;
  actor: string;
  methods: string;
  reads: Reads;
  spaces: string;
  created_at: number;
  expires_at: number | null;
  revoked_at: number | null;
}

const toInfo = (r: Row): TokenInfo => ({
  id: r.id,
  name: r.name,
  actor: r.actor,
  methods: JSON.parse(r.methods) as string[],
  reads: r.reads,
  spaces: JSON.parse(r.spaces) as string[],
  createdAt: r.created_at,
  expiresAt: r.expires_at,
  revokedAt: r.revoked_at,
});

/** A shorter secret could be guessed from a token, with no call to us. */
const SECRET = 32;
const encoder = new TextEncoder();

async function key(secret: string | undefined): Promise<CryptoKey | null> {
  if (secret === undefined || secret.length < SECRET) return null;
  return crypto.subtle.importKey("raw", encoder.encode(secret), { name: "HMAC", hash: "SHA-256" }, false, ["sign", "verify"]);
}

export const hex = (bytes: ArrayBuffer | Uint8Array) => [...new Uint8Array(bytes)].map((b) => b.toString(16).padStart(2, "0")).join("");
const signed = (shard: string, id: string) => encoder.encode(`${shard}\n${id}`);

/** A new id, and the token that carries it. The token is not kept: it is shown this once. */
export async function issue(secret: string | undefined, shard: string): Promise<{ id: string; token: string }> {
  const k = await key(secret);
  if (k === null) throw new Rejected("request", `no tokens can be made: TOKEN_SECRET is not set, or shorter than ${SECRET} characters`);
  const id = hex(crypto.getRandomValues(new Uint8Array(16)));
  return { id, token: `tdb_${id}_${hex(await crypto.subtle.sign("HMAC", k, signed(shard, id)))}` };
}

/** The id a token carries, if it was issued for this shard. */
export async function verify(secret: string | undefined, shard: string, token: string): Promise<string | null> {
  const parts = /^tdb_([0-9a-f]{32})_([0-9a-f]{64})$/.exec(token);
  const k = await key(secret);
  if (parts === null || k === null) return null;
  const [, id, signature] = parts;
  const bytes = Uint8Array.from(signature.match(/../g)!, (h) => parseInt(h, 16));
  return (await crypto.subtle.verify("HMAC", k, bytes, signed(shard, id))) ? id : null;
}

export function saveToken(sql: Sql, id: string, t: TokenInput, methods: string[], now: number): void {
  sql.run(
    "INSERT INTO tokens (id, name, actor, methods, reads, spaces, created_at, expires_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
    id,
    t.name,
    t.actor,
    JSON.stringify(methods),
    t.reads ?? (t.actor === "*" ? "all" : "granted"),
    JSON.stringify(t.spaces ?? [COMMON]),
    now,
    t.expiresAt ?? null,
  );
}

export const tokens = (sql: Sql): TokenInfo[] => sql.all<Row>("SELECT * FROM tokens ORDER BY created_at, rowid").map(toInfo);

/** The rights of a token, if it still has any. */
export function liveToken(sql: Sql, id: string, now: number): TokenInfo | null {
  const row = sql.all<Row>("SELECT * FROM tokens WHERE id = ? AND revoked_at IS NULL AND (expires_at IS NULL OR expires_at > ?)", id, now)[0];
  return row === undefined ? null : toInfo(row);
}

export function revokeToken(sql: Sql, id: string, now: number): void {
  if (sql.all("SELECT 1 FROM tokens WHERE id = ?", id).length === 0) throw new Rejected("request", `no token "${id}"`);
  sql.run("UPDATE tokens SET revoked_at = ? WHERE id = ? AND revoked_at IS NULL", now, id);
}
