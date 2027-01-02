// The trace of a shard as the boundary gives it (contract 10 §5.2), and
// as JSON for whoever reads it. No record holds a term: sizes and
// identities only.

/** The kinds of record a trace is asked for, by the bit of each
 *  (contract 10 §5.1). */
export const KINDS = { slices: 1, turns: 2, messages: 4, calls: 8, exits: 16 } as const;

/** The most actors a trace is of alone. */
export const MAX_TRACED = 64;

/** A record of a trace. A serial and a Reference are decimal strings:
 *  they are of 64 bits. */
export type Traced =
  | { record: "time"; now: number }
  | { record: "slice"; serial: string; reductions: number; beyond: number }
  | { record: "turn"; serial: string; turn: number; outcome: "committed" | "aborted" | "ended"; reductions: number }
  | { record: "sent"; from: string; shard: number; to: string; bytes: number }
  | { record: "taken"; serial: string; bytes: number }
  | { record: "arrived"; shard: number; to: string; bytes: number; delivered: boolean }
  | { record: "call"; serial: string; function: number; reference: string }
  | { record: "reply"; serial: string; reference: string; ok: boolean }
  | { record: "exit"; serial: string; how: number };

const OUTCOMES = ["committed", "aborted", "ended"] as const;

/** The input of `ravm_tracing`: the kinds, and the actors that are
 *  traced alone. */
export function tracingOf(what: number, only: bigint[]): Uint8Array {
  const out = new Uint8Array(2 + 8 * only.length);
  out[0] = what;
  out[1] = only.length;
  const view = new DataView(out.buffer);
  for (const [nth, serial] of only.entries()) view.setBigUint64(2 + 8 * nth, serial, true);
  return out;
}

/** The records of `bytes`, which are records without the count before
 *  them. One with a tag of a later version, and what follows it, is
 *  left out (contract 10 §5.2), as is one that is cut off. */
export function traced(bytes: Uint8Array): Traced[] {
  const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
  const records: Traced[] = [];
  let at = 0;
  const wide = (): string => {
    const value = view.getBigUint64(at, true);
    at += 8;
    return value.toString();
  };
  const narrow = (): number => {
    const value = view.getUint32(at, true);
    at += 4;
    return value;
  };
  const byte = (): number => {
    const value = view.getUint8(at);
    at += 1;
    return value;
  };
  const count = (): number => {
    let value = 0n;
    for (let shift = 0n; shift < 70n; shift += 7n) {
      const group = byte();
      value |= BigInt(group & 0x7f) << shift;
      if (group < 0x80) break;
    }
    return Number(value);
  };
  try {
    while (at < bytes.length) {
      const tag = byte();
      if (tag === 0x01) {
        const now = Number(view.getBigInt64(at, true));
        at += 8;
        records.push({ record: "time", now });
      } else if (tag === 0x02) records.push({ record: "slice", serial: wide(), reductions: count(), beyond: count() });
      else if (tag === 0x03) records.push({ record: "turn", serial: wide(), turn: count(), outcome: OUTCOMES[byte()] ?? "ended", reductions: count() });
      else if (tag === 0x04) records.push({ record: "sent", from: wide(), shard: narrow(), to: wide(), bytes: count() });
      else if (tag === 0x05) records.push({ record: "taken", serial: wide(), bytes: count() });
      else if (tag === 0x06) records.push({ record: "arrived", shard: narrow(), to: wide(), bytes: count(), delivered: byte() === 0 });
      else if (tag === 0x07) records.push({ record: "call", serial: wide(), function: byte(), reference: wide() });
      else if (tag === 0x08) records.push({ record: "reply", serial: wide(), reference: wide(), ok: byte() === 1 });
      else if (tag === 0x09) records.push({ record: "exit", serial: wide(), how: byte() });
      else break;
    }
  } catch {
    // A record that is cut off: what came before it stands.
  }
  return records;
}
