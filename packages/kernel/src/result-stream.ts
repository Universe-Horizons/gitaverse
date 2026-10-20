/**
 * `ResultStream<T>`: a cancellable, back-pressured async iterable whose outcome is a `Result`
 * (architecture.md §5 "Streaming iterator", coding-standards §5.5).
 */
import type { Release } from './call-options.js';
import { deferred, type Deferred } from './deferred.js';
import { AbortedError, AppError } from './errors.js';
import { err, type Result } from './result.js';
import { abortReason, onAbort } from './signals.js';

/** Outcome of a completed stream. `partial` is true when not every record was produced. */
export interface StreamSummary {
  readonly count: number;
  readonly partial: boolean;
}

/**
 * A stream of records plus a `completion` that settles with the stream's outcome.
 *
 * Records already yielded stay valid when `completion` is an `Err`; such errors carry
 * `details.partial` and `details.count` (the number of records delivered). Iterate it once;
 * breaking out of the loop cancels it. A stream that is neither iterated nor cancelled never
 * starts, so its `completion` never settles.
 */
export interface ResultStream<T> extends AsyncIterable<T> {
  readonly completion: Promise<Result<StreamSummary>>;
  /** Aborts the producer and ends iteration; idempotent. `completion` becomes `Err(Cancelled)`. */
  cancel(): void;
}

/** A record waiting in the hand-off queue; `taken` resolves the producer's `push`. */
interface Pending<T> {
  readonly value: T;
  readonly taken: Deferred<undefined>;
}

/** Options of {@link createResultStream}. */
export interface ResultStreamOptions {
  /** External cancellation; when it aborts the stream is cancelled with the signal's reason. */
  readonly signal?: AbortSignal;
}

/**
 * Creates a {@link ResultStream} from a producer.
 *
 * The producer starts lazily, on the first `next()`. `push(record)` resolves once the consumer
 * has taken the record, so a producer that awaits each push is back-pressured to one record in
 * flight. On cancellation (`cancel()`, `break`, or `options.signal`), `signal` aborts, every
 * pending `push` resolves (the producer should then return), and `completion` becomes
 * `Err(Cancelled)` (or the abort reason, e.g. `Timeout`) once the producer has settled.
 *
 * The producer's `Result` becomes `completion`. On `Err`, iteration stops immediately (queued
 * records are dropped) and the error gains `details.partial`/`details.count` unless it already
 * has them. A thrown `AbortedError` (from `throwIfAborted`) is treated as that error; any other
 * exception is a defect: it rejects the pending `next()` and `completion`.
 */
export function createResultStream<T>(
  producer: (
    push: (record: T) => Promise<void>,
    signal: AbortSignal,
  ) => Promise<Result<StreamSummary>>,
  options: ResultStreamOptions = {},
): ResultStream<T> {
  const controller = new AbortController();
  const completion = deferred<Result<StreamSummary>>();
  // Prevent unhandled-rejection reports when a defect rejects a completion nobody awaits.
  completion.promise.catch(() => undefined);

  const queue: Pending<T>[] = [];
  const waiters: Deferred<IteratorResult<T, undefined>>[] = [];
  let started = false;
  let settled = false;
  let ended = false;
  let cancelled = false;
  let delivered = 0;
  let external: Release | undefined;

  const doneResult: IteratorReturnResult<undefined> = Object.freeze({
    done: true,
    value: undefined,
  });

  const withPartial = (error: AppError): AppError => {
    if ('partial' in error.details) return error;
    return AppError.create({
      code: error.code,
      message: error.message,
      retryable: error.retryable,
      details: { ...error.details, partial: delivered > 0, count: delivered },
      ...(error.cause === undefined ? {} : { cause: error.cause }),
    });
  };

  const dropQueue = (): void => {
    for (const item of queue.splice(0)) item.taken.resolve(undefined);
  };

  const end = (): void => {
    ended = true;
    dropQueue();
    for (const w of waiters.splice(0)) w.resolve(doneResult);
  };

  const finish = (result: Result<StreamSummary>): void => {
    settled = true;
    external?.release();
    external = undefined;
    if (!result.ok) end();
    else if (queue.length === 0) end();
    completion.resolve(result);
  };

  const cancelWith = (reason: AppError): void => {
    if (ended && settled) return;
    if (!settled) {
      cancelled = true;
      if (!controller.signal.aborted) controller.abort(reason);
    }
    end();
    if (!started && !settled) finish(err(withPartial(reason)));
  };

  const onSettled = (result: Result<StreamSummary>): void => {
    if (cancelled) finish(err(withPartial(abortReason(controller.signal))));
    else finish(result.ok ? result : err(withPartial(result.error)));
  };

  const onThrown = (e: unknown): void => {
    if (e instanceof AbortedError) {
      finish(err(withPartial(e.error)));
    } else if (cancelled) {
      // The producer surfaced the abort as an exception (e.g. an AbortError); that is expected.
      finish(err(withPartial(abortReason(controller.signal))));
    } else {
      settled = true;
      external?.release();
      external = undefined;
      ended = true;
      dropQueue();
      for (const w of waiters.splice(0)) w.reject(e);
      completion.reject(e);
    }
  };

  const push = (record: T): Promise<void> => {
    if (ended || settled || controller.signal.aborted) return Promise.resolve();
    const waiter = waiters.shift();
    if (waiter !== undefined) {
      delivered++;
      waiter.resolve({ done: false, value: record });
      return Promise.resolve();
    }
    const taken = deferred<undefined>();
    queue.push({ value: record, taken });
    return taken.promise;
  };

  const start = (): void => {
    started = true;
    // The async wrapper turns a synchronous throw of the producer into a rejection.
    const running = (async () => producer(push, controller.signal))();
    void running.then(onSettled, onThrown);
  };

  if (options.signal !== undefined) {
    const source = options.signal;
    external = onAbort(source, () => {
      cancelWith(abortReason(source));
    });
  }

  const iterator: AsyncIterator<T, undefined> = {
    next(): Promise<IteratorResult<T, undefined>> {
      const item = queue.shift();
      if (item !== undefined) {
        delivered++;
        item.taken.resolve(undefined);
        if (settled && queue.length === 0) end();
        return Promise.resolve({ done: false, value: item.value });
      }
      if (ended) return Promise.resolve(doneResult);
      const waiter = deferred<IteratorResult<T, undefined>>();
      waiters.push(waiter);
      if (!started) start();
      return waiter.promise;
    },
    return(): Promise<IteratorResult<T, undefined>> {
      cancelWith(AppError.cancelled());
      return Promise.resolve(doneResult);
    },
    throw(): Promise<IteratorResult<T, undefined>> {
      cancelWith(AppError.cancelled());
      return Promise.resolve(doneResult);
    },
  };

  return {
    completion: completion.promise,
    cancel: () => {
      cancelWith(AppError.cancelled());
    },
    [Symbol.asyncIterator]: () => iterator,
  };
}
