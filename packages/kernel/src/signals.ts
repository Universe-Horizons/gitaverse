/**
 * AbortSignal helpers. Cancellation uses the standard `AbortSignal` everywhere; nothing else may
 * define a token type (architecture.md §6). Abort reasons created here are `AppError`s, so a
 * consumer can tell a timeout (`Timeout`) from a cancellation (`Cancelled`) with
 * {@link abortReason}.
 */
import type { Release, TimerSource } from './call-options.js';
import { AbortedError, AppError } from './errors.js';

const noopRelease: Release = Object.freeze({ release: () => undefined });

/**
 * Runs `fn` once when `signal` aborts; immediately (synchronously) if it already has.
 *
 * @returns a handle whose `release()` detaches the listener; idempotent.
 */
export function onAbort(signal: AbortSignal, fn: () => void): Release {
  if (signal.aborted) {
    fn();
    return noopRelease;
  }
  let attached = true;
  const handler = (): void => {
    attached = false;
    fn();
  };
  signal.addEventListener('abort', handler, { once: true });
  return {
    release: () => {
      if (!attached) return;
      attached = false;
      signal.removeEventListener('abort', handler);
    },
  };
}

/**
 * A signal that aborts as soon as any source aborts, with that source's reason (Node 18
 * replacement for `AbortSignal.any`). `undefined` sources are ignored; with no sources the
 * signal never aborts.
 *
 * `release()` detaches every listener from the sources (it does not abort the linked signal);
 * listeners are also detached automatically once the linked signal aborts. Owners must release
 * in `finally`, otherwise long-lived sources (session, host) accumulate listeners.
 */
export function linkSignals(
  ...signals: readonly (AbortSignal | undefined)[]
): { readonly signal: AbortSignal } & Release {
  const controller = new AbortController();
  const handles: Release[] = [];
  const releaseAll = (): void => {
    for (const h of handles.splice(0)) h.release();
  };
  for (const source of signals) {
    if (source === undefined) continue;
    if (source.aborted) {
      releaseAll();
      controller.abort(source.reason);
      break;
    }
    handles.push(
      onAbort(source, () => {
        releaseAll();
        controller.abort(source.reason);
      }),
    );
  }
  return { signal: controller.signal, release: releaseAll };
}

/**
 * A signal that aborts after `ms` milliseconds of `clock` time with reason `AppError.timeout(ms)`.
 * `ms <= 0` aborts immediately; a non-finite `ms` never aborts. `release()` cancels the timer.
 */
export function timeoutSignal(
  clock: TimerSource,
  ms: number,
): { readonly signal: AbortSignal } & Release {
  const controller = new AbortController();
  if (Number.isNaN(ms) || ms === Number.POSITIVE_INFINITY) {
    return { signal: controller.signal, release: () => undefined };
  }
  if (ms <= 0) {
    controller.abort(AppError.timeout(Math.max(0, ms)));
    return { signal: controller.signal, release: () => undefined };
  }
  let timer: Release | undefined = clock.setTimeout(() => {
    timer = undefined;
    controller.abort(AppError.timeout(ms));
  }, ms);
  return {
    signal: controller.signal,
    release: () => {
      const t = timer;
      timer = undefined;
      t?.release();
    },
  };
}

/**
 * The `AppError` describing why `signal` aborted: its reason when that is an `AppError`
 * (e.g. `Timeout` from {@link timeoutSignal}), `Cancelled` otherwise (e.g. a plain
 * `controller.abort()`).
 */
export function abortReason(signal: AbortSignal): AppError {
  const reason: unknown = signal.reason;
  return AppError.is(reason) ? reason : AppError.cancelled();
}

/**
 * Throws an {@link AbortedError} carrying {@link abortReason} when `signal` has aborted.
 *
 * For loop boundaries inside producers and services; the error is converted back to
 * `Err(Cancelled | Timeout)` before it reaches a public surface (see `createResultStream`,
 * `Result.fromThrowable`).
 */
export function throwIfAborted(signal?: AbortSignal): void {
  if (signal?.aborted === true) throw new AbortedError(abortReason(signal));
}
