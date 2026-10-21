/**
 * The concrete {@link NetworkOperation}: an eagerly started command whose progress events are
 * buffered (bounded, coalescing) for an optional consumer.
 */
import {
  AppError,
  deferred,
  err,
  ok,
  onAbort,
  type Deferred,
  type Release,
  type Result,
  type StreamSummary,
} from '@git-averse/kernel';

import type { NetworkOperation, ProgressEvent } from '../types.js';

/** Upper bound of buffered events per operation. */
export const maxBufferedEvents = 256;

/** What the runner of an operation receives. */
export interface OperationControl {
  /** Aborts when the consumer cancels (cancel(), break, or the call signal). */
  readonly signal: AbortSignal;
  /** Queues an event for the consumer (never blocks). */
  emit(event: ProgressEvent): void;
}

/**
 * Starts `run` immediately and wraps it as a {@link NetworkOperation}.
 *
 * Buffer policy: at most {@link maxBufferedEvents} events wait; when full, the oldest meter
 * update is dropped (the newest of each meter survives), and only when the buffer holds
 * messages alone is the oldest message dropped. `run` must never throw (it returns Err); a
 * defect it throws rejects `result` and `completion`.
 */
export function startOperation<R>(
  run: (control: OperationControl) => Promise<Result<R>>,
  external?: AbortSignal,
): NetworkOperation<R> {
  const controller = new AbortController();
  const queue: ProgressEvent[] = [];
  const waiters: Deferred<IteratorResult<ProgressEvent, undefined>>[] = [];
  const completion = deferred<Result<StreamSummary>>();
  completion.promise.catch(() => undefined);
  let finished = false;
  let cancelled = false;
  let delivered = 0;
  let iterated = false;

  const done: IteratorReturnResult<undefined> = Object.freeze({ done: true, value: undefined });

  const wake = (): void => {
    while (waiters.length > 0) {
      const w = waiters.shift();
      if (w === undefined) break;
      const next = queue.shift();
      if (next !== undefined) {
        delivered++;
        w.resolve({ done: false, value: next });
      } else if (finished || cancelled) {
        w.resolve(done);
      } else {
        waiters.unshift(w);
        break;
      }
    }
  };

  const cancel = (reason?: AppError): void => {
    if (cancelled) return;
    cancelled = true;
    controller.abort(reason ?? AppError.cancelled());
    queue.length = 0;
    wake();
  };

  let stopExternal: Release | undefined;
  if (external !== undefined) {
    stopExternal = onAbort(external, () => {
      cancel(AppError.is(external.reason) ? external.reason : AppError.cancelled());
    });
  }

  const control: OperationControl = {
    signal: controller.signal,
    emit: (event) => {
      if (cancelled || finished) return;
      if (queue.length >= maxBufferedEvents) {
        const meter = queue.findIndex((e) => e.kind === 'progress');
        queue.splice(meter >= 0 ? meter : 0, 1);
      }
      queue.push(event);
      wake();
    },
  };

  const result = run(control).then(
    (r) => {
      finished = true;
      stopExternal?.release();
      if (cancelled) {
        const reason: unknown = controller.signal.reason;
        completion.resolve(err(AppError.is(reason) ? reason : AppError.cancelled()));
      } else {
        completion.resolve(r.ok ? ok({ count: delivered + queue.length, partial: false }) : r);
      }
      wake();
      return r;
    },
    (e: unknown) => {
      finished = true;
      stopExternal?.release();
      completion.reject(e);
      wake();
      throw e;
    },
  );

  // A defect is reported through `result`/`completion`; never as an unhandled rejection.
  result.catch(() => undefined);

  const iterator: AsyncIterator<ProgressEvent, undefined> = {
    next: () => {
      const queued = queue.shift();
      if (queued !== undefined) {
        delivered++;
        return Promise.resolve({ done: false, value: queued });
      }
      if (finished || cancelled) return Promise.resolve(done);
      const w = deferred<IteratorResult<ProgressEvent, undefined>>();
      waiters.push(w);
      return w.promise;
    },
    return: () => {
      if (!finished) cancel();
      return Promise.resolve(done);
    },
  };

  return {
    result,
    completion: completion.promise,
    cancel: () => {
      cancel();
    },
    [Symbol.asyncIterator]: () => {
      // A ResultStream is iterated once; a second iterator sees the end.
      if (iterated) {
        return { next: () => Promise.resolve(done), return: () => Promise.resolve(done) };
      }
      iterated = true;
      return iterator;
    },
  };
}
