/**
 * @git-averse/kernel — dependency-free primitives used by every package (module M-01).
 *
 * Deviations from the plan's interface sketch (implementation-plan.md, M-01), kept minimal:
 *
 * 1. `singleFlight(fn, key)` takes a single argument and an explicit signal:
 *    `fn: (arg, signal) => AsyncResult<T>`, `key: (arg) => string`, returning
 *    `(arg, o?: CallOptions) => AsyncResult<T>`. Subscriber-counted abort needs each caller's
 *    signal and must hand the underlying call its own signal; with variadic arguments the
 *    wrapper cannot tell the trailing `CallOptions` apart from a positional argument. Because an
 *    aborted caller must get a value back while the shared call continues, the function is
 *    `Result`-typed (it returns `Err(Cancelled)` to that caller). Pass a tuple or an object to
 *    key on several values.
 * 2. `SingleValueCache<T, G extends GenerationVector = GenerationVector>`: the kernel cannot see
 *    domain's `ChangeArea`, so generations are a `Readonly<Record<string, number>>` (named
 *    `GenerationVector` to avoid clashing with domain's `Generations`, which is assignable to
 *    it). An optional `{ areas }` restricts the compared areas; a write is also rejected when
 *    the cached entry is newer than `seen`.
 * 3. `ByteBudgetSlice` is an interface with `limit`/`used`/`acquire`/`free`/`attach`/
 *    `setWeight`/`release` so several caches (diffs and blobs of one session) can share one
 *    slice and are evicted when the budget redistributes. `ByteBudget` adds `resize()`.
 *    `ByteBoundedLru` additionally has `peek`, `has`, `size`, `evict` and `dispose`; `Lru`
 *    has `peek`, `has`, `keys`, `max` and an optional `onEvict`.
 * 4. Additive helpers not in the sketch: `errorCodes` (runtime list of `ErrorCode`, for zod
 *    enums), `AbortedError` (what `throwIfAborted` throws; converted back to `Err` by
 *    `createResultStream` / `Result.fromThrowable`), `abortReason(signal)` (`Timeout` vs
 *    `Cancelled` from an abort reason), `Result.fromPromise`, `REDACTED`, `STDERR_TAIL_MAX`,
 *    `logLevels`, `EventBus.listenerCount/clear`. `createResultStream` and `createLogger` take
 *    an optional options object (`{ signal }`, `{ clock }`) — the kernel has no clock of its own.
 * 5. `EventBus<M extends { [K in keyof M]: unknown }>` instead of `Record<string, unknown>` so
 *    event maps may be declared as interfaces too (every `Record` map still satisfies it).
 */
export { assertNever, invariant, type Brand } from './assert.js';
export type { CallOptions, Priority, Release, TimerSource } from './call-options.js';
export { deferred, type Deferred } from './deferred.js';
export {
  AbortedError,
  AppError,
  STDERR_TAIL_MAX,
  errorCodes,
  type AppErrorInit,
  type ErrorCode,
  type ErrorDetails,
  type Message,
} from './errors.js';
export { EventBus } from './event-bus.js';
export {
  createLogger,
  logLevels,
  type LogLevel,
  type LogRecord,
  type Logger,
  type LoggerOptions,
  type LoggerSink,
} from './logger.js';
export { Lru, type LruOptions } from './lru.js';
export { noopMetrics, type Counter, type Histogram, type Metrics, type Tags } from './metrics.js';
export {
  ByteBoundedLru,
  ByteBudget,
  type ByteBoundedLruOptions,
  type ByteBudgetSlice,
  type ByteConsumer,
} from './byte-budget.js';
export { Result, err, ok, type AsyncResult, type Err, type Ok } from './result.js';
export {
  createResultStream,
  type ResultStream,
  type ResultStreamOptions,
  type StreamSummary,
} from './result-stream.js';
export { REDACTED, redact, secret, type Secret } from './secret.js';
export { abortReason, linkSignals, onAbort, throwIfAborted, timeoutSignal } from './signals.js';
export { singleFlight } from './single-flight.js';
export {
  SingleValueCache,
  type GenerationVector,
  type SingleValueCacheOptions,
} from './single-value-cache.js';
export { yieldEvery } from './yield-every.js';
