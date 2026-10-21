/** Cancellation helpers: aborts become `Err(Cancelled | Timeout)`, never thrown errors. */
import { abortReason, err, type Result } from '@git-averse/kernel';

/** `Err(Cancelled)` (or `Timeout`, from the abort reason) for an aborted signal. */
export function abortedResult(signal: AbortSignal): Result<never> {
  return err(abortReason(signal));
}

/** A signal that never aborts (for `queued-only` handlers once they run). */
export const neverAborts: AbortSignal = new AbortController().signal;
