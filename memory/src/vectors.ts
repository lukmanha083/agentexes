// Semantic search is bought, not built: an embedder turns text into a
// vector, and a vector index names the nearest facts. Both are outside the
// shard and asked asynchronously. The identifier of a vector is that of what
// it was made from, a fact ("f"), a message ("m"), a run ("r") or a skill
// ("k"), so what the index returns can be checked against the store.

import type { Sql } from "./sql";

export interface Embedder {
  embed(texts: string[], signal?: AbortSignal): Promise<number[][]>;
}

/** The first letter of an id. */
export type Kind = "f" | "m" | "r" | "k";

export interface VectorIndex {
  /** The most ids a query returns, if there is a most. */
  most?: number;
  upsert(items: { id: string; values: number[] }[]): Promise<void>;
  remove(ids: string[]): Promise<void>;
  /** The ids of the nearest vectors of a kind, the nearest first. Kinds are kept apart, so that many of one do not hide another. */
  query(values: number[], topK: number, kind: Kind): Promise<string[]>;
}

/** Workers AI. A call takes 100 texts at most. */
export function workersAi(ai: Ai, model: string): Embedder {
  return {
    async embed(texts) {
      const out: number[][] = [];
      for (let i = 0; i < texts.length; i += 100) {
        const answer = (await ai.run(model as never, { text: texts.slice(i, i + 100) } as never)) as unknown as {
          data: number[][];
        };
        out.push(...answer.data);
      }
      return out;
    },
  };
}

/** Any server that speaks the embeddings API of OpenAI: for a model run nearby. */
export function httpEmbedder(url: string, model: string): Embedder {
  return {
    async embed(texts, signal) {
      const response = await fetch(url, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ model, input: texts }),
        signal,
      });
      if (!response.ok) throw new Error(`the embedder answered ${response.status}`);
      const answer = (await response.json()) as { data: { index: number; embedding: number[] }[] };
      return answer.data.sort((a, b) => a.index - b.index).map((d) => d.embedding);
    },
  };
}

/**
 * A stand-in for an embedder, for tests and for running with nothing
 * outside: words hashed into a vector. Texts that share words come out
 * near; it knows nothing of meaning.
 */
export function hashEmbedder(dimensions = 256): Embedder {
  return {
    async embed(texts) {
      return texts.map((text) => {
        const v = new Array<number>(dimensions).fill(0);
        for (const word of text.toLowerCase().match(/[\p{L}\p{N}]+/gu) ?? []) {
          let h = 2166136261;
          for (let i = 0; i < word.length; i++) h = Math.imul(h ^ word.charCodeAt(i), 16777619);
          v[(h >>> 1) % dimensions] += h & 1 ? 1 : -1;
        }
        return v;
      });
    },
  };
}

/**
 * Vectorize, a namespace for a shard and a kind. A query returns 100 ids at most.
 *
 * A namespace narrows a query and no more: an id is one vector in the whole
 * index, and the ids of facts are the same in every shard. So the shard is
 * part of the id, in base64 since an id has 64 bytes at most.
 */
export function vectorize(index: Vectorize, shard: DurableObjectId): VectorIndex {
  const hex = shard.toString();
  const bytes = hex.match(/../g)!.map((byte) => parseInt(byte, 16));
  const prefix = `${btoa(String.fromCharCode(...bytes)).replaceAll("=", "")}:`;
  // A namespace too has 64 bytes at most, which the id of the shard in hex fills.
  const namespace = (kind: string) => (kind === "f" ? hex : prefix + kind);
  return {
    most: 100,
    async upsert(items) {
      for (let i = 0; i < items.length; i += 1000) {
        await index.upsert(items.slice(i, i + 1000).map(({ id, values }) => ({ id: prefix + id, values, namespace: namespace(id[0]) })));
      }
    },
    async remove(ids) {
      for (let i = 0; i < ids.length; i += 100) await index.deleteByIds(ids.slice(i, i + 100).map((id) => prefix + id));
    },
    async query(values, topK, kind) {
      const answer = await index.query(values, { topK: Math.min(topK, 100), namespace: namespace(kind) });
      return answer.matches.map((m) => m.id.slice(prefix.length));
    },
  };
}

function unit(values: number[]): Float32Array {
  const v = Float32Array.from(values);
  const length = Math.hypot(...v) || 1;
  return v.map((x) => x / length);
}

/**
 * A vector index in the shard's own store, read whole for every query. It
 * is here for tests and for running with nothing outside, and is good for
 * some thousands of facts; it is not the design, which keeps vectors out.
 */
export function localVectors(sql: Sql): VectorIndex {
  return {
    async upsert(items) {
      for (const item of items) {
        sql.run("INSERT OR REPLACE INTO vectors (fact_id, data) VALUES (?, ?)", item.id, unit(item.values).buffer as ArrayBuffer);
      }
    },
    async remove(ids) {
      for (const id of ids) sql.run("DELETE FROM vectors WHERE fact_id = ?", id);
    },
    async query(values, topK, kind) {
      const q = unit(values);
      const scored: [string, number][] = [];
      for (const row of sql.all<{ fact_id: string; data: ArrayBuffer }>("SELECT fact_id, data FROM vectors WHERE substr(fact_id, 1, 1) = ?", kind)) {
        const v = new Float32Array(row.data);
        if (v.length !== q.length) continue; // of another embedder
        let dot = 0;
        for (let i = 0; i < v.length; i++) dot += v[i] * q[i];
        scored.push([row.fact_id, dot]);
      }
      return scored.sort((a, b) => b[1] - a[1]).slice(0, topK).map(([id]) => id);
    },
  };
}
