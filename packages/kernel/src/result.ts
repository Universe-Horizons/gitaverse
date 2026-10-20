/**
 * `Result` — the value-level error channel for expected failures (coding-standards §5).
 */
import { AbortedError, AppError } from './errors.js';

/** The success branch of a {@link Result}. */
export interface Ok<T> {
  readonly ok: true;
  readonly value: T;
}

/** The failure branch of a {@link Result}. */
export interface Err<E> {
  readonly ok: false;
  readonly error: E;
}

/**
 * The outcome of an operation that can fail in an expected way.
 *
 * Narrow with `r.ok` (or `Result.isOk` / `Result.isErr`). Defects are not represented here:
 * they throw.
 */
export type Result<T, E = AppError> = Ok<T> | Err<E>;

/** An asynchronous {@link Result} whose failure is always an {@link AppError}. */
export type AsyncResult<T> = Promise<Result<T>>;

/** Wraps `value` in the success branch. */
export const ok = <T>(value: T): Ok<T> => ({ ok: true, value });

/** Wraps `error` in the failure branch. */
export const err = <E>(error: E): Err<E> => ({ ok: false, error });

type OkValue<R> = R extends Ok<infer T> ? T : never;
type ErrValue<R> = R extends Err<infer E> ? E : never;

/** Maps an unknown thrown value to an `AppError`; aborts and thrown `AppError`s keep their identity. */
function defaultOnError(e: unknown): AppError {
  if (e instanceof AbortedError) return e.error;
  if (AppError.is(e)) return e;
  return AppError.create({
    code: 'Internal',
    message: { key: 'error.internal', fallback: 'An unexpected error occurred.' },
    cause: e,
  });
}

/**
 * Combinators over {@link Result}. All are pure and never throw (except where the callback does).
 */
export const Result = {
  /** Applies `f` to a success value; failures pass through unchanged. */
  map<T, U, E>(r: Result<T, E>, f: (value: T) => U): Result<U, E> {
    return r.ok ? ok(f(r.value)) : r;
  },

  /** Applies `f` to a failure; successes pass through unchanged. */
  mapErr<T, E, F>(r: Result<T, E>, f: (error: E) => F): Result<T, F> {
    return r.ok ? r : err(f(r.error));
  },

  /** Chains a fallible step after a success (monadic bind). */
  andThen<T, U, E, F = E>(r: Result<T, E>, f: (value: T) => Result<U, F>): Result<U, E | F> {
    return r.ok ? f(r.value) : r;
  },

  /**
   * Collects a list (or tuple) of results: all values in order, or the first failure.
   *
   * @returns Ok with the values in input order, or the first Err encountered.
   */
  all<const R extends readonly Result<unknown, unknown>[]>(
    results: R,
  ): Result<{ -readonly [K in keyof R]: OkValue<R[K]> }, ErrValue<R[number]>> {
    const values: unknown[] = [];
    for (const r of results) {
      // The element type is R[number]; its error is exactly ErrValue<R[number]>.
      if (!r.ok) return r as Err<ErrValue<R[number]>>;
      values.push(r.value);
    }
    // `values` holds each element's ok value at the same index, which is the mapped tuple type.
    return ok(values as { -readonly [K in keyof R]: OkValue<R[K]> });
  },

  /** The success value, or `fallback` on failure. */
  unwrapOr<T, U, E>(r: Result<T, E>, fallback: U): T | U {
    return r.ok ? r.value : fallback;
  },

  /**
   * Runs `fn`, converting a thrown exception to `Err`.
   *
   * Use only to wrap external code that throws for expected cases (e.g. `JSON.parse`).
   * Without `onError`, a thrown {@link AbortedError} becomes its `Cancelled`/`Timeout` error, a
   * thrown `AppError` is kept, and anything else becomes `Internal` with the exception as `cause`.
   */
  fromThrowable<T>(fn: () => T, onError: (e: unknown) => AppError = defaultOnError): Result<T> {
    try {
      return ok(fn());
    } catch (e: unknown) {
      return err(onError(e));
    }
  },

  /** Async counterpart of `fromThrowable`: awaits `p` and converts a rejection to `Err`. */
  async fromPromise<T>(
    p: PromiseLike<T>,
    onError: (e: unknown) => AppError = defaultOnError,
  ): AsyncResult<T> {
    try {
      return ok(await p);
    } catch (e: unknown) {
      return err(onError(e));
    }
  },

  /** Type guard for the success branch. */
  isOk<T, E>(r: Result<T, E>): r is Ok<T> {
    return r.ok;
  },

  /** Type guard for the failure branch. */
  isErr<T, E>(r: Result<T, E>): r is Err<E> {
    return !r.ok;
  },
} as const;
