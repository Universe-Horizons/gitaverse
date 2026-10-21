/** Small shared helpers: error construction, JSON narrowing and input validation. */
import {
  AppError,
  abortReason,
  err,
  onAbort,
  type ErrorCode,
  type ErrorDetails,
  type Result,
} from '@git-averse/kernel';
import type { ClockPort } from '@git-averse/ports';

/** An adapter error (redacted by `AppError.create`). */
export function dcError(
  code: ErrorCode,
  key: string,
  fallback: string,
  details?: ErrorDetails,
  retryable?: boolean,
): AppError {
  return AppError.create({
    code,
    message: { key: `bitbucketDc.${key}`, fallback },
    ...(details === undefined ? {} : { details }),
    ...(retryable === undefined ? {} : { retryable }),
  });
}

/** `err(dcError(...))`. */
export function dcFail<T = never>(
  code: ErrorCode,
  key: string,
  fallback: string,
  details?: ErrorDetails,
  retryable?: boolean,
): Result<T> {
  return err(dcError(code, key, fallback, details, retryable));
}

/** `Err(Unsupported)` naming the missing feature. */
export function unsupported<T = never>(feature: string, fallback: string): Result<T> {
  return dcFail('Unsupported', 'unsupported', fallback, { feature });
}

/** `Err(Cancelled | Timeout)` for an aborted signal, `undefined` otherwise. */
export function abortedResult(signal: AbortSignal | undefined): Result<never> | undefined {
  return signal?.aborted === true ? err(abortReason(signal)) : undefined;
}

/** A response did not have the documented shape; mappers throw it, `guard` converts it. */
export class MalformedResponse extends Error {
  constructor(readonly what: string) {
    super(`malformed response: ${what}`);
    this.name = 'MalformedResponse';
  }
}

/** Runs a mapper and turns {@link MalformedResponse} into `Err(Io)` (never retried). */
export function guard<T>(what: string, fn: () => T): Result<T> {
  try {
    return { ok: true, value: fn() };
  } catch (e: unknown) {
    if (e instanceof MalformedResponse) {
      return dcFail('Io', 'malformed', `Bitbucket sent an unexpected ${what} response.`, {
        problem: e.what,
      });
    }
    throw e;
  }
}

/** A JSON object. */
export type Rec = Readonly<Record<string, unknown>>;

/** Narrows to a plain JSON object. */
export function asRec(x: unknown): Rec | undefined {
  // A non-null, non-array object produced by JSON.parse is a plain record.
  return typeof x === 'object' && x !== null && !Array.isArray(x) ? (x as Rec) : undefined;
}

/** Required object field. */
export function reqRec(x: unknown, what: string): Rec {
  const r = asRec(x);
  if (r === undefined) throw new MalformedResponse(`${what} is not an object`);
  return r;
}

/** Required array. */
export function reqArr(x: unknown, what: string): readonly unknown[] {
  if (!Array.isArray(x)) throw new MalformedResponse(`${what} is not an array`);
  // Array.isArray narrows to any[]; elements stay unknown.
  return x as readonly unknown[];
}

/** Optional string field. */
export function optStr(r: Rec | undefined, k: string): string | undefined {
  const v = r?.[k];
  return typeof v === 'string' ? v : undefined;
}

/** Required non-empty string field. */
export function reqStr(r: Rec | undefined, k: string, what: string): string {
  const v = optStr(r, k);
  if (v === undefined || v.length === 0) throw new MalformedResponse(`${what}.${k} is missing`);
  return v;
}

/** Optional finite number field. */
export function optNum(r: Rec | undefined, k: string): number | undefined {
  const v = r?.[k];
  return typeof v === 'number' && Number.isFinite(v) ? v : undefined;
}

/** Required finite number field. */
export function reqNum(r: Rec | undefined, k: string, what: string): number {
  const v = optNum(r, k);
  if (v === undefined) throw new MalformedResponse(`${what}.${k} is missing`);
  return v;
}

/** Optional boolean field. */
export function optBool(r: Rec | undefined, k: string): boolean | undefined {
  const v = r?.[k];
  return typeof v === 'boolean' ? v : undefined;
}

/** Whether `s` contains a C0 control character or DEL. */
export function hasControlChar(s: string): boolean {
  for (let i = 0; i < s.length; i++) {
    const c = s.charCodeAt(i);
    if (c < 0x20 || c === 0x7f) return true;
  }
  return false;
}

/** Epoch milliseconds to whole Unix seconds (0 for anything unusable). */
export function toSeconds(ms: number | undefined): number {
  return ms === undefined || ms < 0 ? 0 : Math.floor(ms / 1000);
}

/** Lower-case host without trailing dot. */
export function normalizeHost(host: string): string {
  const h = host.trim().toLowerCase();
  return h.endsWith('.') ? h.slice(0, -1) : h;
}

/** The host name without `:port`. */
export function hostName(host: string): string {
  if (host.startsWith('[')) {
    const close = host.indexOf(']');
    return close < 0 ? host : host.slice(0, close + 1);
  }
  const colon = host.lastIndexOf(':');
  return colon < 0 ? host : host.slice(0, colon);
}

/** Truncates to `max` UTF-16 units without splitting a surrogate pair. */
export function truncate(text: string, max: number): string {
  if (text.length <= max) return text;
  let end = max;
  const c = text.charCodeAt(end - 1);
  if (c >= 0xd800 && c <= 0xdbff) end--;
  return `${text.slice(0, end)}…`;
}

/** Waits `ms` on the clock; resolves `Err(Cancelled | Timeout)` when `signal` aborts first. */
export function sleep(clock: ClockPort, ms: number, signal?: AbortSignal): Promise<Result<void>> {
  const early = abortedResult(signal);
  if (early !== undefined) return Promise.resolve(early);
  return new Promise((resolve) => {
    let abortHandle: { release(): void } | undefined;
    const timer = clock.setTimeout(() => {
      abortHandle?.release();
      resolve({ ok: true, value: undefined });
    }, ms);
    if (signal !== undefined) {
      abortHandle = onAbort(signal, () => {
        timer.release();
        resolve(err(abortReason(signal)));
      });
    }
  });
}
