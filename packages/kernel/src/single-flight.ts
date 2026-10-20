/**
 * Single-flight with subscriber-counted abort (architecture.md §5): concurrent calls with the
 * same key share one underlying call, which is aborted only when every caller has aborted.
 */
import type { CallOptions } from './call-options.js';
import { deferred } from './deferred.js';
import { err, type AsyncResult, type Result } from './result.js';
import { abortReason, onAbort } from './signals.js';

interface Flight<T> {
  readonly controller: AbortController;
  readonly promise: Promise<Result<T>>;
  /** Callers still waiting (callers without a signal never leave). */
  subscribers: number;
}

/**
 * Wraps `fn` so that concurrent calls whose `key(arg)` is equal share one execution.
 *
 * - The first caller starts `fn(arg, signal)`; later callers with the same key join it until it
 *   settles (results are not cached afterwards).
 * - A caller whose `o.signal` aborts gets `Err(Cancelled)` (or its signal's `AppError` reason,
 *   e.g. `Timeout`) immediately and leaves the flight. `signal` passed to `fn` aborts only when
 *   the last remaining caller leaves; a caller without a signal keeps the flight alive.
 * - Once a flight is aborted, the next caller with that key starts a new one.
 * - A rejection of `fn` (a defect) rejects every caller still waiting.
 *
 * `o.timeoutMs` and `o.priority` are not interpreted here; pass a `timeoutSignal` as `o.signal`.
 */
export function singleFlight<A, T>(
  fn: (arg: A, signal: AbortSignal) => AsyncResult<T>,
  key: (arg: A) => string,
): (arg: A, o?: CallOptions) => AsyncResult<T> {
  const flights = new Map<string, Flight<T>>();

  const start = (k: string, arg: A): Flight<T> => {
    const controller = new AbortController();
    // The async wrapper turns a synchronous throw of `fn` into a rejection.
    const promise = (async () => fn(arg, controller.signal))();
    const flight: Flight<T> = { controller, promise, subscribers: 0 };
    const forget = (): void => {
      if (flights.get(k) === flight) flights.delete(k);
    };
    // Handled branch: a defect with no remaining caller must not become an unhandled rejection.
    void promise.then(forget, forget);
    flights.set(k, flight);
    return flight;
  };

  return (arg: A, o?: CallOptions): AsyncResult<T> => {
    const signal = o?.signal;
    if (signal?.aborted === true) return Promise.resolve(err(abortReason(signal)));
    const k = key(arg);
    const flight = flights.get(k) ?? start(k, arg);
    flight.subscribers++;
    if (signal === undefined) return flight.promise;

    const outcome = deferred<Result<T>>();
    let done = false;
    const leave = onAbort(signal, () => {
      if (done) return;
      done = true;
      flight.subscribers--;
      const reason = abortReason(signal);
      if (flight.subscribers === 0) {
        if (flights.get(k) === flight) flights.delete(k);
        flight.controller.abort(reason);
      }
      outcome.resolve(err(reason));
    });
    flight.promise.then(
      (result) => {
        leave.release();
        if (done) return;
        done = true;
        outcome.resolve(result);
      },
      (e: unknown) => {
        leave.release();
        if (done) return;
        done = true;
        // Defects propagate unchanged to the callers that are still waiting.
        outcome.reject(e);
      },
    );
    return outcome.promise;
  };
}
