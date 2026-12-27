// The gateway beside the object of a site, which can be made to fail.

import gateway from "../src/index";
import { Site as Database } from "../../../timeseries/worker/src/site";

/** What happens to a batch: it fails before it is stored, or after. */
export type Trouble = "none" | "before" | "after";

export class Site extends Database {
  troubles: Trouble[] = [];
  /** The rows the runtime counted, which is what is billed. */
  rows = 0;

  constructor(ctx: DurableObjectState, env: Env) {
    super(ctx, env);
    const { sql } = ctx.storage;
    const exec = sql.exec.bind(sql);
    sql.exec = ((query: string, ...bound: unknown[]) => {
      const cursor = exec(query, ...bound);
      this.rows += cursor.rowsWritten;
      return cursor;
    }) as typeof sql.exec;
  }

  /** Not a call to the network, in a test. */
  override async where(): Promise<string | null> {
    this.ctx.storage.kv.put("made", true);
    return "TST";
  }

  override async batch(source: number, batch: Uint8Array) {
    const trouble = this.troubles.shift() ?? "none";
    if (trouble === "before") throw new Error("lost before it was stored");
    const told = await super.batch(source, batch);
    if (trouble === "after") throw new Error("lost after it was stored");
    return told;
  }
}

export default gateway;
