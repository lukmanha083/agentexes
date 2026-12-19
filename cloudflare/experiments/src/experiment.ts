/** What an experiment was asked: the query of the request, as it was given. */
export type Params = Record<string, string>;

/** What an experiment found. Numbers, texts and truth values only, so that
 *  two results can be held against each other line for line. */
export type Measured = Record<string, number | string | boolean | null>;

/** A part of an experiment that runs inside the object. */
export type Step = (state: DurableObjectState, params: Params, env: Env) => Promise<Measured>;

/** Asks the object of this run for one of the experiment's steps. Two
 *  calls that are not awaited one after the other are two events of the
 *  object at once. */
export type Ask = (step: string, params?: Params) => Promise<Measured>;

/** One experiment. It runs in a Durable Object that was made for this run
 *  and whose storage is deleted after it: either `run` alone, as one event
 *  of the object, or `drive` in the Worker, which asks the object for the
 *  `steps` as it needs them. */
export interface Experiment {
  /** The fact of specification §18 it tests; null for one that tests the
   *  frame or what a contract left to be verified. */
  fact: number | null;
  about: string;
  run?: Step;
  drive?(ask: Ask, params: Params): Promise<Measured>;
  steps?: Record<string, Step>;
  /** What the object does when its alarm fires, once a step has named
   *  this experiment as the alarm's (`owns_alarm`). */
  alarm?(state: DurableObjectState, retry: number): Promise<void>;
}

/** Another object for the one of this run to call: the same one each time
 *  it is asked for, and no other run's; with `nth`, one of several. With
 *  `far`, it is made in another
 *  part of the world, if it is not made yet. The Worker does not delete
 *  its storage, so it is to write nothing. */
export function peer(state: DurableObjectState, env: Env, far = false, nth = 0) {
  const id = env.LAB.idFromName(`peer ${nth === 0 ? "" : `${nth} `}of ${state.id.toString()}`);
  return env.LAB.get(id, far ? { locationHint: "weur" } : undefined);
}

/** Names `experiment` as the one whose `alarm` runs when the alarm of this
 *  object fires. */
export async function owns_alarm(state: DurableObjectState, experiment: string): Promise<void> {
  await state.storage.put(ALARM_OF, experiment);
}

export const ALARM_OF = "alarm-of";

/** The version of the Worker that the object in this memory was made by:
 *  set when the object is made. */
export const deployed = { version: "" };

/** The least, the middle and the greatest of `values`, under names that
 *  begin with `name`. */
export function spread(name: string, values: number[]): Measured {
  const sorted = [...values].sort((a, b) => a - b);
  return {
    [`${name}: least`]: sorted[0] ?? null,
    [`${name}: median`]: sorted[Math.floor(sorted.length / 2)] ?? null,
    [`${name}: most`]: sorted[sorted.length - 1] ?? null,
  };
}

/** The answer to one request: what was run, when and on what, and what was
 *  measured (docs/ravm/platform.md §2). */
export interface Result {
  experiment: string;
  fact: number | null;
  about: string;
  ran_at: string;
  compatibility_date: string;
  version: string;
  params: Params;
  /** What was found; or, of a run that failed, what the failure said and
   *  the object it ran in. That a platform refuses something is a result. */
  measured?: Measured;
  error?: string;
  object?: string;
  /** What deleting the object's storage after the run failed with, if it
   *  did: `POST /clear/ID` with `object` deletes it then. */
  not_cleared?: string;
}

/** A whole number from the parameters, within bounds: an experiment is not
 *  to be made arbitrarily large by a request. */
export function whole(params: Params, name: string, otherwise: number, most: number): number {
  const given = params[name];
  if (given === undefined) return otherwise;
  const value = Number(given);
  if (!Number.isInteger(value) || value < 1 || value > most) {
    throw new BadParam(`${name} must be a whole number from 1 to ${most}`);
  }
  return value;
}

/** One of `choices`, from the parameters. */
export function one<const T extends string>(
  params: Params,
  name: string,
  choices: readonly T[],
): T {
  const given = params[name] ?? choices[0];
  if (!choices.includes(given as T)) {
    throw new BadParam(`${name} must be one of ${choices.join(", ")}`);
  }
  return given as T;
}

/** `length` bytes that no engine can make smaller. */
export function noise(length: number): Uint8Array {
  const bytes = new Uint8Array(length);
  // The platform fills at most 65,536 bytes in one call.
  for (let at = 0; at < length; at += 65_536) {
    crypto.getRandomValues(bytes.subarray(at, Math.min(at + 65_536, length)));
  }
  return bytes;
}

/** What an error says, for a result. */
export function said(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}

export class BadParam extends Error {}
