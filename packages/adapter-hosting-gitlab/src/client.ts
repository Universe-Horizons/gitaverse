/**
 * The HTTP layer of the GitLab adapter: authentication, per-operation deadlines, retry with
 * exponential backoff and error mapping. Everything goes through `HttpClientPort`.
 */
import {
  abortReason,
  err,
  linkSignals,
  ok,
  secret,
  timeoutSignal,
  type AppError,
  type AsyncResult,
  type CallOptions,
  type Release,
  type Result,
} from '@git-averse/kernel';
import type { HttpMethod, HttpRequest } from '@git-averse/ports';

import {
  gitlabError,
  isRateLimited,
  mapHttpError,
  retryAfterMs,
  type RawResponse,
} from './errors.js';
import type { ProviderContext } from './provider-types.js';
import { resolveBases, withQuery, type Bases } from './urls.js';

/** Retry with backoff of idempotent requests (and of rate-limited ones, which were not processed). */
export interface RetryPolicy {
  /** Total attempts per request (1: never retry). */
  readonly maxAttempts: number;
  readonly baseDelayMs: number;
  readonly maxDelayMs: number;
  /** A `Retry-After` longer than this is returned to the caller instead of waited for. */
  readonly maxRetryAfterMs: number;
}

export const defaultRetryPolicy: RetryPolicy = Object.freeze({
  maxAttempts: 3,
  baseDelayMs: 250,
  maxDelayMs: 4000,
  maxRetryAfterMs: 10_000,
});

/** Limits on response sizes. */
const MAX_JSON_BYTES = 16 * 1024 * 1024;
const MAX_TEXT_BYTES = 64 * 1024 * 1024;

/** A successful (2xx) response. */
export interface ApiResponse extends RawResponse {
  /** Parsed body; `undefined` for an empty one. */
  readonly json: unknown;
}

/** The per-operation call options: the caller's signal plus the operation deadline. */
export interface Scope {
  readonly signal?: AbortSignal;
  readonly priority?: CallOptions['priority'];
  readonly correlationId?: string;
}

/** One request to the API. */
export interface ApiRequest {
  readonly method: HttpMethod;
  /** Path below the API root (`projects/1/issues`), without leading slash. */
  readonly path: string;
  readonly query?: Readonly<Record<string, string | number | boolean | undefined>>;
  readonly body?: unknown;
  /** Answer as text (diffs) instead of JSON. */
  readonly text?: boolean;
  /** Fail with `AuthFailed` (no request) when the connection is anonymous. */
  readonly requireAuth?: boolean;
  /** Custom mapping of non-2xx responses; `undefined` falls back to the standard mapping. */
  readonly mapError?: (res: RawResponse) => AppError | undefined;
}

const idempotent: ReadonlySet<HttpMethod> = new Set(['GET', 'HEAD', 'PUT', 'DELETE']);
const retryableStatus: ReadonlySet<number> = new Set([502, 503, 504]);
const decoder = new TextDecoder('utf-8');

/** Stateless-per-call client for one connection. */
export class GitlabClient {
  readonly #ctx: ProviderContext;
  readonly #retry: RetryPolicy;
  readonly #bases: Result<Bases>;

  constructor(ctx: ProviderContext, retry: RetryPolicy) {
    this.#ctx = ctx;
    this.#retry = retry;
    this.#bases = resolveBases(ctx.host, ctx.baseUrl);
  }

  /** The web root (for building clone URLs); Err when the base URL is invalid. */
  get bases(): Result<Bases> {
    return this.#bases;
  }

  get clock(): ProviderContext['clock'] {
    return this.#ctx.clock;
  }

  /**
   * Runs one public operation under the caller's signal and `timeoutMs` deadline (spanning every
   * request and retry of the operation). A failure after the signal fired is reported as
   * `Cancelled` or `Timeout`, whatever the lower layer said.
   */
  async run<T>(o: CallOptions | undefined, fn: (scope: Scope) => AsyncResult<T>): AsyncResult<T> {
    if (o?.signal?.aborted === true) return err(abortReason(o.signal));
    const releases: Release[] = [];
    let signal = o?.signal;
    if (o?.timeoutMs !== undefined) {
      const timer = timeoutSignal(this.#ctx.clock, o.timeoutMs);
      releases.push(timer);
      const linked = linkSignals(o.signal, timer.signal);
      releases.push(linked);
      signal = linked.signal;
    }
    const scope: Scope = {
      ...(signal === undefined ? {} : { signal }),
      ...(o?.priority === undefined ? {} : { priority: o.priority }),
      ...(o?.correlationId === undefined ? {} : { correlationId: o.correlationId }),
    };
    try {
      const result = await fn(scope);
      if (!result.ok && signal?.aborted === true) return err(abortReason(signal));
      return result;
    } finally {
      for (const r of releases) r.release();
    }
  }

  /** Performs a request; 2xx is `Ok`, everything else the mapped error. */
  async call(req: ApiRequest, scope: Scope): AsyncResult<ApiResponse> {
    if (!this.#bases.ok) return this.#bases;
    const url = `${this.#bases.value.api}/${withQuery(req.path, req.query ?? {})}`;
    const canRetry = idempotent.has(req.method);
    for (let attempt = 1; ; attempt++) {
      if (scope.signal?.aborted === true) return err(abortReason(scope.signal));
      const token = await this.#ctx.token(callOptions(scope));
      if (!token.ok) return token;
      if (req.requireAuth === true && (token.value === null || token.value.length === 0)) {
        return err(gitlabError('AuthFailed', 'anonymous', 'Not signed in to GitLab.'));
      }
      const headers: Record<string, string | ReturnType<typeof secret>> = {
        accept: req.text === true ? 'text/plain, */*' : 'application/json',
        'user-agent': 'git-averse',
      };
      if (token.value !== null && token.value.length > 0) {
        headers['authorization'] = secret(`Bearer ${token.value}`);
      }
      let body: string | undefined;
      if (req.body !== undefined) {
        headers['content-type'] = 'application/json';
        body = JSON.stringify(req.body);
      }
      const httpReq: HttpRequest = {
        method: req.method,
        url,
        headers,
        ...(body === undefined ? {} : { body }),
        maxResponseBytes: req.text === true ? MAX_TEXT_BYTES : MAX_JSON_BYTES,
        // A redirect would resend the token to wherever the server points; the API has none.
        followRedirects: false,
      };
      const res = await this.#ctx.http.request(httpReq, callOptions(scope));
      this.#ctx.logger.debug('gitlab request', {
        method: req.method,
        path: req.path,
        attempt,
        status: res.ok ? res.value.status : res.error.code,
      });
      if (!res.ok) {
        if (
          canRetry &&
          res.error.code === 'Io' &&
          res.error.retryable &&
          attempt < this.#retry.maxAttempts
        ) {
          if (!(await this.sleep(this.#backoff(attempt), scope))) return aborted(scope);
          continue;
        }
        return res;
      }
      const raw: RawResponse = {
        status: res.value.status,
        headers: res.value.headers,
        text: decoder.decode(res.value.body),
      };
      if (raw.status >= 200 && raw.status < 300) return parseBody(raw, req.text === true);
      if (attempt < this.#retry.maxAttempts) {
        const wait = this.#retryWait(raw, canRetry, attempt);
        if (wait !== undefined) {
          if (!(await this.sleep(wait, scope))) return aborted(scope);
          continue;
        }
      }
      return err(req.mapError?.(raw) ?? mapHttpError(raw, this.#ctx.clock.now()));
    }
  }

  #backoff(attempt: number): number {
    return Math.min(this.#retry.maxDelayMs, this.#retry.baseDelayMs * 2 ** (attempt - 1));
  }

  /** How long to wait before retrying, or `undefined` when the response is final. */
  #retryWait(res: RawResponse, canRetry: boolean, attempt: number): number | undefined {
    if (isRateLimited(res)) {
      const wait = retryAfterMs(res.headers, this.#ctx.clock.now());
      return wait <= this.#retry.maxRetryAfterMs ? wait : undefined;
    }
    if (canRetry && retryableStatus.has(res.status)) {
      const header = res.headers['retry-after'];
      const asked =
        header === undefined ? undefined : retryAfterMs(res.headers, this.#ctx.clock.now());
      if (asked !== undefined) return asked <= this.#retry.maxRetryAfterMs ? asked : undefined;
      return this.#backoff(attempt);
    }
    return undefined;
  }

  /** Waits `ms` on the connection's clock; false when the scope's signal fired first. */
  sleep(ms: number, scope: Scope): Promise<boolean> {
    return new Promise((resolve) => {
      const signal = scope.signal;
      if (signal?.aborted === true) {
        resolve(false);
        return;
      }
      let onAbort: (() => void) | undefined;
      const timer = this.#ctx.clock.setTimeout(() => {
        if (signal !== undefined && onAbort !== undefined)
          signal.removeEventListener('abort', onAbort);
        resolve(true);
      }, ms);
      if (signal !== undefined) {
        onAbort = (): void => {
          timer.release();
          resolve(false);
        };
        signal.addEventListener('abort', onAbort, { once: true });
      }
    });
  }
}

function callOptions(scope: Scope): CallOptions {
  return {
    ...(scope.signal === undefined ? {} : { signal: scope.signal }),
    ...(scope.priority === undefined ? {} : { priority: scope.priority }),
    ...(scope.correlationId === undefined ? {} : { correlationId: scope.correlationId }),
  };
}

function aborted(scope: Scope): Result<never> {
  return err(
    scope.signal === undefined
      ? gitlabError('Cancelled', 'cancelled', 'Cancelled.')
      : abortReason(scope.signal),
  );
}

function parseBody(raw: RawResponse, asText: boolean): Result<ApiResponse> {
  if (asText || raw.text.trim() === '') return ok({ ...raw, json: undefined });
  try {
    return ok({ ...raw, json: JSON.parse(raw.text) as unknown }); // JSON.parse yields unknown data, checked by the mappers
  } catch {
    return err(
      gitlabError('ParseError', 'badJson', 'GitLab answered with something that is not JSON.', {
        status: raw.status,
      }),
    );
  }
}
