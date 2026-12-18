/** Computes for `rounds` rounds and gives a number that depends on all of
 *  them, so that no engine leaves the work out. A round is a few
 *  nanoseconds; how many, the experiment that uses this measures. */
export function compute(rounds: number): number {
  let x = 0x9e3779b9;
  for (let round = 0; round < rounds; round += 1) {
    x ^= x << 13;
    x ^= x >>> 17;
    x ^= x << 5;
  }
  return x >>> 0;
}

/** The ways an event can stop for a moment, by the names the experiments
 *  give them. */
export const WAYS = {
  /** Does not stop: what the others are held against. */
  nothing: async () => {},
  /** Waits for a promise that is settled already. */
  microtask: async () => {
    await Promise.resolve();
  },
  "wait 0": async () => {
    await scheduler.wait(0);
  },
  "timeout 0": async () => {
    await new Promise((resolve) => setTimeout(resolve, 0));
  },
  "wait 1": async () => {
    await scheduler.wait(1);
  },
  /** Waits until what was written is durable; nothing was written. */
  sync: async (state: DurableObjectState) => {
    await state.storage.sync();
  },
  /** Reads a key of the key-value interface that is not there. */
  "kv get": async (state: DurableObjectState) => {
    await state.storage.get("not-there");
  },
  /** Writes a row, and then waits for no time. */
  "write, wait 0": async (state: DurableObjectState) => {
    state.storage.sql.exec("INSERT INTO written (at) VALUES (NULL)");
    await scheduler.wait(0);
  },
} satisfies Record<string, (state: DurableObjectState) => Promise<void>>;

export type Way = keyof typeof WAYS;
export const WAY_NAMES = Object.keys(WAYS) as Way[];
