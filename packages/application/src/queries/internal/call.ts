/**
 * Internal helpers shared by the query services: call scoping (signal + deadline), error
 * constructors, bounded concurrency and per-session tokens.
 */
import {
  AppError,
  abortReason,
  err,
  linkSignals,
  timeoutSignal,
  type AsyncResult,
  type CallOptions,
  type Priority,
  type Result,
  type TimerSource,
} from '@git-averse/kernel';

/** The options handed to child calls plus the cleanup of what was allocated for them. */
export interface CallScope {
  /** Aborts on the caller's signal or when the deadline (`o.timeoutMs`) elapses. */
  readonly signal: AbortSignal | undefined;
  /** Options for child calls: the scoped signal and the effective priority. */
  readonly options: CallOptions;
  /** Detaches listeners and cancels the deadline timer; idempotent. */
  release(): void;
}

/**
 * Scopes a public call. With a clock, `o.timeoutMs` becomes one deadline for the whole call
 * (a `timeoutSignal` linked with `o.signal`); without one it is passed through to child calls,
 * which honour it individually.
 */
export function callScope(
  o: CallOptions | undefined,
  clock: TimerSource | undefined,
  defaultPriority: Priority,
): CallScope {
  const priority = o?.priority ?? defaultPriority;
  const correlation = o?.correlationId === undefined ? {} : { correlationId: o.correlationId };
  if (o?.timeoutMs === undefined || clock === undefined) {
    const signal = o?.signal;
    const timeout = o?.timeoutMs === undefined ? {} : { timeoutMs: o.timeoutMs };
    return {
      signal,
      options: {
        ...(signal === undefined ? {} : { signal }),
        priority,
        ...timeout,
        ...correlation,
      },
      release: () => undefined,
    };
  }
  const deadline = timeoutSignal(clock, o.timeoutMs);
  const link = linkSignals(o.signal, deadline.signal);
  return {
    signal: link.signal,
    options: { signal: link.signal, priority, ...correlation },
    release: () => {
      link.release();
      deadline.release();
    },
  };
}

/** Runs `fn` inside a {@link callScope}, releasing it however `fn` ends. */
export async function scoped<T>(
  o: CallOptions | undefined,
  clock: TimerSource | undefined,
  defaultPriority: Priority,
  fn: (scope: CallScope) => AsyncResult<T>,
): AsyncResult<T> {
  const scope = callScope(o, clock, defaultPriority);
  try {
    if (scope.signal?.aborted === true) return err(abortReason(scope.signal));
    return await fn(scope);
  } finally {
    scope.release();
  }
}

/** `Err(Cancelled | Timeout)` when `signal` has aborted, otherwise `undefined`. */
export function abortedResult(signal: AbortSignal | undefined): Result<never> | undefined {
  return signal?.aborted === true ? err(abortReason(signal)) : undefined;
}

/** An `InvalidArgument` failure. */
export function invalidArgument(
  key: string,
  fallback: string,
  params?: Readonly<Record<string, string | number>>,
): Result<never> {
  return err(
    AppError.create({
      code: 'InvalidArgument',
      message: params === undefined ? { key, fallback } : { key, fallback, params },
    }),
  );
}

/** An error of `code` with a translatable message. */
export function appError(
  code: AppError['code'],
  key: string,
  fallback: string,
  params?: Readonly<Record<string, string | number>>,
): AppError {
  return AppError.create({
    code,
    message: params === undefined ? { key, fallback } : { key, fallback, params },
  });
}

/**
 * Maps `items` through `fn` with at most `limit` calls in flight; stops at the first `Err`
 * (in-flight calls finish, no new ones start) and returns it.
 */
export async function mapLimit<T, U>(
  items: readonly T[],
  limit: number,
  fn: (item: T, index: number) => AsyncResult<U>,
): AsyncResult<U[]> {
  const out: U[] = new Array<U>(items.length);
  let next = 0;
  let failure: Result<never> | undefined;
  const worker = async (): Promise<void> => {
    while (failure === undefined && next < items.length) {
      const index = next++;
      // `index < items.length` was checked just above.
      const r = await fn(items[index] as T, index);
      if (!r.ok) {
        failure ??= r;
        return;
      }
      out[index] = r.value;
    }
  };
  const workers: Promise<void>[] = [];
  for (let i = 0; i < Math.max(1, Math.min(limit, items.length)); i++) workers.push(worker());
  await Promise.all(workers);
  return failure ?? { ok: true, value: out };
}

const tokens = new WeakMap<object, number>();
let nextToken = 1;

/**
 * A process-unique number for `owner` (a session object), so keys of single-flight maps and
 * caches never collide between two sessions that report the same id (two registries).
 */
export function tokenOf(owner: object): number {
  let t = tokens.get(owner);
  if (t === undefined) {
    t = nextToken++;
    tokens.set(owner, t);
  }
  return t;
}

/** A stable cache-key text of a plain options object (keys sorted, `undefined` dropped). */
export function stableKey(value: object): string {
  const entries = Object.entries(value)
    .filter(([, v]) => v !== undefined)
    .sort(([a], [b]) => (a < b ? -1 : a > b ? 1 : 0));
  return JSON.stringify(entries);
}
