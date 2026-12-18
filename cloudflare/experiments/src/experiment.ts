/** What an experiment was asked: the query of the request, as it was given. */
export type Params = Record<string, string>;

/** What an experiment found. Numbers, texts and truth values only, so that
 *  two results can be held against each other line for line. */
export type Measured = Record<string, number | string | boolean | null>;

/** One experiment. It runs inside a Durable Object that was made for this
 *  run and whose storage is deleted after it. */
export interface Experiment {
  /** The fact of specification §18 it tests; null for one that tests the frame. */
  fact: number | null;
  about: string;
  run(state: DurableObjectState, params: Params): Promise<Measured>;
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
  measured: Measured;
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

export class BadParam extends Error {}
