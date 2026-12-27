/**
 * The files of a sandbox, for the Container of its name (contract 09
 * §4.6; docs/ravm/platform.md §33). A Container has no binding and no
 * way out: what it asks of the host `sandbox.files` by HTTP is routed
 * here by the object that started it (`src/vessel.ts`), and answered
 * from the bucket the sandboxes keep their transfers and their store in
 * (`sandbox/worker/src/transfers.js`, `store.js`: the keys and the
 * bounds here are theirs, and change with them).
 *
 *   GET    /transfer/NAME    its bytes
 *   PUT    /transfer/NAME    stores the body, which has its Content-Length
 *   DELETE /transfer/NAME
 *   GET | PUT | DELETE /store/NAME    the same, of the store
 *
 * The sandbox is the one the entrypoint was made for, never one a
 * request names.
 */

import { WorkerEntrypoint } from "cloudflare:workers";

/** The host a Container asks. */
export const FILES_HOST = "sandbox.files";

/** Whose files, and the binding of the bucket they are in. */
export interface Carried {
  sandbox: string;
  bucket: string;
}

const NAME = /^[A-Za-z0-9_][A-Za-z0-9_.-]{0,63}$/;
/** As the sandbox has them: a transfer, the transfers of a sandbox and
 *  the objects of its store. What a store holds together is the
 *  deployment's to say (`FILES_STORE_MB`, as `STORE_MAX_MB` of the
 *  sandbox's Worker: 0 is no store), and this if it does not. */
const TRANSFER_BYTES = 16 << 20;
const TRANSFERS = 32;
const STORED = 1000;
const STORE_MB = 1024;

const folders = (sandbox: string): [string, string] => [`transfers/${sandbox}/`, `store/${sandbox}/`];
const said = (status: number, code: string): Response => Response.json({ ok: false, error: { code } }, { status });

/** The objects under `prefix`. */
async function listed(bucket: R2Bucket, prefix: string): Promise<R2Object[]> {
  const found: R2Object[] = [];
  for (let cursor: string | undefined; ; ) {
    const page = await bucket.list({ prefix, ...(cursor === undefined ? {} : { cursor }) });
    found.push(...page.objects);
    if (!page.truncated) return found;
    cursor = page.cursor;
  }
}

/** Deletes the transfers and the store of `sandbox`: how many objects. */
export async function cleared(bucket: R2Bucket, sandbox: string): Promise<number> {
  let count = 0;
  for (const prefix of folders(sandbox)) {
    const keys = (await listed(bucket, prefix)).map((object) => object.key);
    for (let at = 0; at < keys.length; at += 500) await bucket.delete(keys.slice(at, at + 500));
    count += keys.length;
  }
  return count;
}

export class Files extends WorkerEntrypoint<Env, Carried> {
  override async fetch(request: Request): Promise<Response> {
    const { sandbox, bucket: binding } = this.ctx.props;
    const bucket = (this.env as unknown as Record<string, R2Bucket | undefined>)[binding];
    if (bucket === undefined) return said(503, "not_available");
    const asked = /^\/(transfer|store)\/([^/]+)$/.exec(new URL(request.url).pathname);
    if (asked === null || !NAME.test(asked[2]!)) return said(400, "invalid_arguments");
    const name = asked[2]!;
    const [transfers, store] = folders(sandbox);
    const moved = asked[1] === "transfer";
    const megabytes = Number((this.env as unknown as { FILES_STORE_MB?: string }).FILES_STORE_MB ?? STORE_MB);
    const room = (Number.isFinite(megabytes) && megabytes >= 0 ? megabytes : STORE_MB) * (1 << 20);
    if (!moved && room === 0) return said(503, "not_available");
    const prefix = moved ? transfers : store;
    const key = prefix + name;
    if (request.method === "GET") {
      const object = await bucket.get(key);
      if (object === null) return said(404, moved ? "no_transfer" : "no_stored");
      return new Response(object.body, { headers: { "content-type": "application/octet-stream", "content-length": String(object.size) } });
    }
    if (request.method === "DELETE") {
      await bucket.delete(key);
      return Response.json({ ok: true });
    }
    if (request.method !== "PUT") return said(405, "invalid_arguments");
    // A body that is refused is read to its end first: the instance is
    // still sending it, and is to read the answer.
    const refused = async (status: number, code: string): Promise<Response> => {
      await request.body?.pipeTo(new WritableStream()).catch(() => undefined);
      return said(status, code);
    };
    const header = request.headers.get("content-length");
    const length = Number(header);
    if (request.body === null || header === null || !Number.isSafeInteger(length) || length < 0) return refused(411, "length_required");
    if (moved && length > TRANSFER_BYTES) return refused(413, "too_large");
    // Refused before anything is written, as the sandbox refuses it.
    const objects = await listed(bucket, prefix);
    const old = objects.find((object) => object.key === key);
    if (old === undefined && objects.length >= (moved ? TRANSFERS : STORED)) return refused(409, moved ? "too_many_transfers" : "too_many_stored");
    const held = objects.reduce((sum, object) => sum + object.size, 0) - (old?.size ?? 0);
    if (!moved && held + length > room) return refused(507, "store_full");
    // Passed on as it arrives: it is never whole in memory.
    await bucket.put(key, request.body.pipeThrough(new FixedLengthStream(length)));
    return Response.json({ ok: true, name, bytes: length });
  }
}
