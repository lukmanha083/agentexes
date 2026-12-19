import type { Experiment } from "../experiment";
import { alarm } from "./alarm";
import { bulk } from "./bulk";
import { busy } from "./busy";
import { commit } from "./commit";
import { cpu } from "./cpu";
import { deploy } from "./deploy";
import { gate } from "./gate";
import { isolate } from "./isolate";
import { limit } from "./limit";
import { memory_limit } from "./memory";
import { order } from "./order";
import { payload } from "./payload";
import { restart } from "./restart";
import { row } from "./row";
import { runtime } from "./runtime";
import { stub } from "./stub";
import { transaction } from "./transaction";
import { yielding } from "./yield";

/** Every experiment, by the name it is asked for. */
const EXPERIMENTS: Record<string, Experiment> = { row, limit, commit, transaction, bulk, yield: yielding, cpu, busy, alarm, gate, order, payload, stub, runtime, memory: memory_limit, isolate, restart, deploy };

/** The experiment of that name, if there is one: a name such as
 *  `constructor` is not one because an object has it. */
export function experiment(name: string): Experiment | undefined {
  return Object.hasOwn(EXPERIMENTS, name) ? EXPERIMENTS[name] : undefined;
}

/** The experiments, for the list. */
export function all(): [string, Experiment][] {
  return Object.entries(EXPERIMENTS);
}
