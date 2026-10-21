/**
 * `CompositeCommand` (Composite pattern): runs steps in order and reports each step's outcome.
 * Steps are independent commands (each journaled on its own), so a failure part-way keeps what
 * the earlier steps did — e.g. commit-and-push (F-052): when the push fails, the commit stays
 * (journaled, undoable) and the result says which step failed.
 */
import { err, ok, type AppError, type AsyncResult, type CallOptions } from '@git-averse/kernel';

/** One step of a composite command. */
export interface CompositeStep<T = unknown> {
  /** Stable name (`commit`, `push`) used in the outcome. */
  readonly name: string;
  run(o: CallOptions): AsyncResult<T>;
}

/** What happened to one step. */
export type CompositeStepOutcome =
  | { readonly name: string; readonly status: 'ok'; readonly value: unknown }
  | { readonly name: string; readonly status: 'failed'; readonly error: AppError }
  | { readonly name: string; readonly status: 'skipped' };

/** The outcome of a composite command whose first step succeeded. */
export interface CompositeResult {
  /** `partial`: a later step failed (or the run was cancelled); earlier steps stay done. */
  readonly status: 'completed' | 'partial';
  readonly steps: readonly CompositeStepOutcome[];
}

/** Runs steps in order with partial-failure semantics. */
export class CompositeCommand {
  readonly name: string;
  readonly #steps: readonly CompositeStep[];

  constructor(name: string, steps: readonly CompositeStep[]) {
    this.name = name;
    this.#steps = steps;
  }

  /**
   * Runs every step until one fails.
   *
   * @returns Err with the first step's error when it fails (nothing was done); otherwise Ok,
   * `partial` when a later step failed or the signal aborted before it (later steps
   * `skipped`). Steps already done are never rolled back.
   */
  async run(o: CallOptions = {}): AsyncResult<CompositeResult> {
    const outcomes: CompositeStepOutcome[] = [];
    let failed = false;
    for (const step of this.#steps) {
      if (failed) {
        outcomes.push({ name: step.name, status: 'skipped' });
        continue;
      }
      if (o.signal?.aborted === true && outcomes.length > 0) {
        failed = true;
        outcomes.push({ name: step.name, status: 'skipped' });
        continue;
      }
      const r = await step.run(o);
      if (r.ok) {
        outcomes.push({ name: step.name, status: 'ok', value: r.value });
        continue;
      }
      if (outcomes.length === 0) return err(r.error);
      failed = true;
      outcomes.push({ name: step.name, status: 'failed', error: r.error });
    }
    return ok({ status: failed ? 'partial' : 'completed', steps: outcomes });
  }
}
