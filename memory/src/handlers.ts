import type { Check } from "./extract";
import type { Job, Operation } from "./memory";

/**
 * The work of a job of one kind. What it returns is written in the
 * transaction that marks the job done. A job is run at least once, so a
 * handler must do no harm when it is run again. If it throws `Rejected`
 * the job has failed for good; if it throws anything else it is tried
 * again later. The signal is aborted when it has taken too long.
 */
export type JobHandler = (job: Job, env: Env, signal: AbortSignal) => Operation[] | void | Promise<Operation[] | void>;

/** The handlers of the release, by the kind of job. */
export const handlers: Record<string, JobHandler> = {
  /** Writes later: the payload is `{ ops }`, written when the job is due. */
  transact: (job) => (job.payload as { ops: Operation[] }).ops,
};

/**
 * The checks of the release, by the name an event gives in `confirm`: each
 * looks a claim up in what the software knows, the payments, the courier.
 */
export const checks: Record<string, Check> = {};
