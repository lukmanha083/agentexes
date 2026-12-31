// A gate: the puts of one sandbox into one folder of the bucket are admitted
// one after another.
//
// The store and the transfers bound what a sandbox keeps (store.js,
// transfers.js) by looking at the bucket before they write to it. Two puts
// that looked at the same time both saw room and both wrote. So the look is
// made here, in a queue, and a put that was admitted counts against the
// bound until it has ended: the next one sees the bucket and what is on its
// way there.
//
// A gate is in the memory of whatever holds it and of nothing else. One
// deployment has one object for a sandbox's gates (`Puts` in index.js), which
// every request and every command asks; without it the gates are those of
// the isolate that runs the code (`gateOf`), as in the tests.

/**
 * How long a put counts that has said nothing: its caller was lost. A put
 * that is under way says so again within that time (`again`), however long
 * it takes.
 */
export const HELD_MS = 30 * 60_000;

export class Gate {
  constructor(now = () => Date.now()) {
    this.now = now;
    this.queue = Promise.resolve();
    this.pending = new Map();
    this.last = 0;
    // Admissions asked and not yet decided.
    this.asked = 0;
  }

  // Whether nothing is on its way and nothing waits to be decided.
  get idle() {
    return this.pending.size === 0 && this.asked === 0;
  }

  // Runs `check(pending)` when every admission asked before this one has
  // been decided: `pending` is the puts on their way, `{name, bytes}` each.
  // If it does not throw, this put is one of them until the function that
  // is returned is called, or until `HELD_MS` after that function's `again`
  // was last called, or the put admitted.
  admit(name, bytes, check) {
    this.asked += 1;
    const decided = this.queue.then(async () => {
      const now = this.now();
      for (const [token, put] of this.pending) if (put.until <= now) this.pending.delete(token);
      await check([...this.pending.values()]);
      const token = ++this.last;
      const put = { name, bytes, until: now + HELD_MS };
      this.pending.set(token, put);
      const ended = () => void this.pending.delete(token);
      ended.again = () => void (put.until = this.now() + HELD_MS);
      return ended;
    });
    this.queue = decided.then(
      () => void (this.asked -= 1),
      () => void (this.asked -= 1),
    );
    return decided;
  }
}

// The gates of this isolate, by folder. One that nothing waits at or passes
// is dropped when there are many, so the names of sandboxes do not add up;
// one that is in use is never dropped, or a second gate of its folder would
// admit beside it.
const gates = new Map();

/** The gate of `folder` in this isolate. */
export function gateOf(folder) {
  let gate = gates.get(folder);
  if (!gate) {
    if (gates.size >= 256) {
      for (const [name, old] of gates) if (old.idle) gates.delete(name);
    }
    gate = new Gate();
    gates.set(folder, gate);
  }
  return gate;
}
