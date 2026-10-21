/**
 * Per-call cancellation scope: links the caller's signal with an optional `timeoutMs` deadline.
 */
import {
  abortReason,
  linkSignals,
  timeoutSignal,
  type AppError,
  type CallOptions,
  type Release,
  type TimerSource,
} from '@git-averse/kernel';

/** Timers that never keep the process alive (deadlines and retry back-off only). */
export const unrefTimers: TimerSource = {
  now: () => Date.now(),
  setTimeout: (fn, ms) => {
    const handle = setTimeout(fn, Math.max(0, ms));
    handle.unref();
    return {
      release: () => {
        clearTimeout(handle);
      },
    };
  },
};

/** A linked signal for one call; release it in `finally`. */
export interface CallScope extends Release {
  readonly signal: AbortSignal;
  /** The `Cancelled` / `Timeout` error when the scope has aborted, otherwise `undefined`. */
  aborted(): AppError | undefined;
}

/** Builds the scope of one call from its options (`signal` and `timeoutMs`). */
export function callScope(
  o: CallOptions | undefined,
  timers: TimerSource = unrefTimers,
  defaultTimeoutMs?: number,
): CallScope {
  const ms = o?.timeoutMs ?? defaultTimeoutMs;
  const deadline = ms === undefined ? undefined : timeoutSignal(timers, ms);
  const linked = linkSignals(o?.signal, deadline?.signal);
  return {
    signal: linked.signal,
    aborted: () => (linked.signal.aborted ? abortReason(linked.signal) : undefined),
    release: () => {
      linked.release();
      deadline?.release();
    },
  };
}

/** Resolves after `ms` (unref'd timer), or early when `signal` aborts. Never rejects. */
export function sleep(ms: number, signal?: AbortSignal): Promise<void> {
  return new Promise((resolve) => {
    if (signal?.aborted === true) {
      resolve();
      return;
    }
    const onAbortFn = (): void => {
      timer.release();
      resolve();
    };
    const timer = unrefTimers.setTimeout(() => {
      signal?.removeEventListener('abort', onAbortFn);
      resolve();
    }, ms);
    signal?.addEventListener('abort', onAbortFn, { once: true });
  });
}
