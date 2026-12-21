/** The body of `request`, read until it is more than `most` bytes: then
 *  null, and the rest is not read. */
export async function body(request: Request, most: number): Promise<Uint8Array | null> {
  if (request.body === null) return new Uint8Array();
  const parts: Uint8Array[] = [];
  let length = 0;
  const reader = request.body.getReader();
  for (;;) {
    const { done, value } = await reader.read();
    if (done) break;
    length += value.byteLength;
    if (length > most) {
      await reader.cancel();
      return null;
    }
    parts.push(value);
  }
  const bytes = new Uint8Array(length);
  let at = 0;
  for (const part of parts) {
    bytes.set(part, at);
    at += part.byteLength;
  }
  return bytes;
}

export function said(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}

/** The JSON of `value`, written with an explicit stack: a term of an answer
 *  may be nested as deep as its document, which the recursion of
 *  `JSON.stringify` cannot follow. */
export function stringify(value: unknown): string {
  const out: string[] = [];
  // Each open container: its entries, its keys if it is an object, and the
  // number written so far.
  const open: { entries: unknown[]; keys: string[] | null; at: number }[] = [];
  const start = (value: unknown): void => {
    if (Array.isArray(value)) {
      out.push("[");
      open.push({ entries: value, keys: null, at: 0 });
    } else if (value !== null && typeof value === "object") {
      const keys = Object.keys(value);
      out.push("{");
      open.push({ entries: keys.map((key) => (value as Record<string, unknown>)[key]), keys, at: 0 });
    } else {
      out.push(JSON.stringify(value));
    }
  };
  start(value);
  while (open.length > 0) {
    const top = open[open.length - 1]!;
    if (top.at === top.entries.length) {
      out.push(top.keys === null ? "]" : "}");
      open.pop();
      continue;
    }
    if (top.at > 0) out.push(",");
    if (top.keys !== null) out.push(`${JSON.stringify(top.keys[top.at])}:`);
    start(top.entries[top.at]);
    top.at += 1;
  }
  return out.join("");
}

export function answer(status: number, body: unknown, headers: Record<string, string> = {}): Response {
  return new Response(`${stringify(body)}\n`, {
    status,
    headers: { "Content-Type": "application/json; charset=utf-8", ...headers },
  });
}
