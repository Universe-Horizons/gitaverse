/**
 * The HTTP layer of the GitHub adapter: authentication, same-origin redirects, retry with
 * exponential backoff for idempotent requests, rate-limit handling, pagination headers and the
 * status to `AppError` mapping. Every request goes through {@link GithubClient.call}.
 *
 * Security: the token is attached only to requests whose URL is under the configured API origin
 * (redirects to other origins are refused, pagination cursors are page numbers, never URLs), is
 * passed to the HTTP port as a `Secret`, and is validated against header injection.
 */
import {
  AppError,
  abortReason,
  err,
  ok,
  secret,
  type AsyncResult,
  type CallOptions,
  type Logger,
  type Release,
  type Result,
  type Secret,
} from '@git-averse/kernel';
import type { ClockPort, HttpClientPort, HttpMethod, HttpResponse } from '@git-averse/ports';

import type { Endpoints } from './config.js';
import { invalid } from './config.js';
import { apiMessage, isRateLimited, mapFailure, retryAfterMs, textOf } from './errors.js';
import type { ApiMessage, FailedResponse } from './errors.js';

/** Retry tuning. */
export interface RetryPolicy {
  /** Total attempts for an idempotent request (default 3). */
  readonly maxAttempts: number;
  /** First backoff (default 250 ms); doubles per attempt. */
  readonly baseDelayMs: number;
  /** Backoff cap (default 4000 ms). */
  readonly maxDelayMs: number;
  /** A rate-limit wait up to this long is waited out for idempotent requests (default 2000 ms). */
  readonly maxAutoWaitMs: number;
}

export const defaultRetryPolicy: RetryPolicy = {
  maxAttempts: 3,
  baseDelayMs: 250,
  maxDelayMs: 4000,
  maxAutoWaitMs: 2000,
};

/** One API request. */
export interface ApiRequest {
  readonly method: HttpMethod;
  /** Path under the REST base, starting with `/` (already encoded). Ignored when `url` is set. */
  readonly path?: string;
  /** Absolute URL under the API origin (GraphQL). */
  readonly url?: string;
  readonly query?: Readonly<Record<string, string | number | boolean | undefined>>;
  readonly body?: unknown;
  readonly accept?: string;
  /** Short phrase for messages ("listing pull requests"). */
  readonly what: string;
  /** Fail with `AuthFailed` before touching the network when there is no token. */
  readonly requireAuth?: boolean;
  /** Safe to repeat (default: GET and HEAD). */
  readonly idempotent?: boolean;
  /** Cap on the response body. */
  readonly maxResponseBytes?: number;
  /** Maps a failed response before the default mapping; `undefined` falls through. */
  readonly mapError?: (res: FailedResponse, msg: ApiMessage) => AppError | undefined;
}

/** A successful (2xx) response. */
export interface ApiReply {
  readonly status: number;
  readonly headers: Readonly<Record<string, string>>;
  readonly body: Uint8Array;
  /** Page number of `rel="next"` in the `Link` header, `null` on the last page. */
  readonly nextPage: number | null;
}

/** Everything the client needs. */
export interface ClientDeps {
  readonly http: HttpClientPort;
  readonly clock: ClockPort;
  readonly logger: Logger;
  readonly endpoints: Result<Endpoints>;
  token(o?: CallOptions): AsyncResult<Secret | null>;
  readonly retry?: Partial<RetryPolicy>;
}

const maxRedirects = 3;
const defaultMaxBytes = 32 * 1024 * 1024;
const retryableStatuses: ReadonlySet<number> = new Set([502, 503, 504]);
const userAgent = 'git-averse-hosting-github';

/** Page of `rel="next"` in a `Link` header value, or `null`. */
export function nextPageOf(link: string | undefined): number | null {
  if (link === undefined) return null;
  for (const part of link.split(/,\s*(?=<)/)) {
    const rel = /;\s*rel=(?:"([^"]*)"|([^\s;,]+))/i.exec(part);
    if (!(rel?.[1] ?? rel?.[2] ?? '').toLowerCase().split(/\s+/).includes('next')) continue;
    const m = /^\s*<([^>]*)>/.exec(part);
    if (m?.[1] === undefined) continue;
    try {
      const page = new URL(m[1]).searchParams.get('page');
      if (page !== null && /^[1-9]\d{0,5}$/.test(page)) return Number(page);
    } catch {
      return null;
    }
  }
  return null;
}

/** A token that is safe to place into a header value. */
function tokenOk(token: string): boolean {
  // Printable ASCII only: no whitespace or control characters (header injection) and nothing the
  // HTTP stack would refuse or re-encode in a header value.
  return token.length > 0 && token.length <= 4096 && /^[\x21-\x7e]+$/.test(token);
}

export class GithubClient {
  readonly #deps: ClientDeps;
  readonly #retry: RetryPolicy;

  constructor(deps: ClientDeps) {
    this.#deps = deps;
    this.#retry = { ...defaultRetryPolicy, ...deps.retry };
  }

  get endpoints(): Result<Endpoints> {
    return this.#deps.endpoints;
  }

  /** The configured GraphQL endpoint, or the configuration error. */
  graphqlUrl(): Result<string> {
    const e = this.#deps.endpoints;
    return e.ok ? ok(e.value.graphql) : e;
  }

  /** Performs `req`; `Ok` only for 2xx statuses. */
  async call(req: ApiRequest, o?: CallOptions): AsyncResult<ApiReply> {
    const eps = this.#deps.endpoints;
    if (!eps.ok) return eps;
    if (o?.signal?.aborted === true) return err(abortReason(o.signal));

    const token = await this.#deps.token(o);
    if (!token.ok) return token;
    if (token.value === null && req.requireAuth === true) return err(noToken(req.what));
    if (token.value !== null && !tokenOk(token.value)) return err(badToken(req.what));

    const url = this.#url(eps.value, req);
    if (!url.ok) return url;

    const deadline =
      o?.timeoutMs === undefined ? undefined : this.#deps.clock.monotonic() + o.timeoutMs;
    const idempotent = req.idempotent ?? (req.method === 'GET' || req.method === 'HEAD');
    const maxAttempts = idempotent ? this.#retry.maxAttempts : 1;

    let hops = 0;
    let target = url.value;
    let method = req.method;
    for (let attempt = 1; ; attempt++) {
      const remaining = this.#remaining(deadline, o);
      if (!remaining.ok) return remaining;

      const res = await this.#deps.http.request(
        {
          method,
          url: target,
          headers: this.#headers(req, token.value),
          ...(req.body === undefined || method === 'GET' ? {} : { body: JSON.stringify(req.body) }),
          maxResponseBytes: req.maxResponseBytes ?? defaultMaxBytes,
          followRedirects: false,
        },
        {
          ...(o?.signal === undefined ? {} : { signal: o.signal }),
          ...(remaining.value === undefined ? {} : { timeoutMs: remaining.value }),
          ...(o?.priority === undefined ? {} : { priority: o.priority }),
          ...(o?.correlationId === undefined ? {} : { correlationId: o.correlationId }),
        },
      );

      if (!res.ok) {
        const e = res.error;
        if (e.code === 'Io' && e.retryable && attempt < maxAttempts) {
          const slept = await this.#sleep(this.#backoff(attempt), o, deadline);
          if (!slept.ok) return slept;
          continue;
        }
        return res;
      }
      const r = res.value;

      if (r.status >= 300 && r.status < 400 && r.status !== 304) {
        const next = this.#redirect(eps.value, target, r, method, req.what, ++hops);
        if (!next.ok) return next;
        target = next.value.url;
        method = next.value.method;
        attempt--; // a redirect is not a retry
        continue;
      }
      if (r.status >= 200 && r.status < 300) return ok(this.#reply(r));

      const failed: FailedResponse = { status: r.status, headers: r.headers, body: r.body };
      const msg = apiMessage(r.body);
      if (attempt < maxAttempts) {
        const wait = this.#waitBeforeRetry(failed, msg, attempt);
        if (wait !== undefined) {
          this.#deps.logger.debug('github.retry', { status: r.status, attempt, waitMs: wait });
          const slept = await this.#sleep(wait, o, deadline);
          if (!slept.ok) return slept;
          continue;
        }
      }
      const custom = req.mapError?.(failed, msg);
      return err(custom ?? mapFailure(failed, { what: req.what, nowMs: this.#deps.clock.now() }));
    }
  }

  /** JSON body of a reply; `ParseError` on malformed JSON. */
  json(reply: ApiReply, what: string): Result<unknown> {
    try {
      return ok(JSON.parse(textOf(reply.body)));
    } catch {
      return err(
        AppError.create({
          code: 'ParseError',
          message: {
            key: 'github.badJson',
            fallback: 'GitHub sent a malformed JSON response while {what}.',
            params: { what },
          },
        }),
      );
    }
  }

  #url(eps: Endpoints, req: ApiRequest): Result<string> {
    let base: string;
    if (req.url !== undefined) {
      if (!req.url.startsWith(`${eps.origin}/`)) {
        return err(invalid('url.origin', 'Refusing a request outside the GitHub API origin.'));
      }
      base = req.url;
    } else {
      if (!req.path?.startsWith('/')) return err(invalid('url.path', 'Invalid request path.'));
      base = eps.rest + req.path;
    }
    if (req.query === undefined) return ok(base);
    const params = new URLSearchParams();
    for (const [k, v] of Object.entries(req.query)) if (v !== undefined) params.set(k, String(v));
    const qs = params.toString();
    return ok(qs === '' ? base : `${base}?${qs}`);
  }

  #headers(req: ApiRequest, token: Secret | null): Record<string, string | Secret> {
    const h: Record<string, string | Secret> = {
      accept: req.accept ?? 'application/vnd.github+json',
      'x-github-api-version': '2022-11-28',
      'user-agent': userAgent,
    };
    if (req.body !== undefined) h['content-type'] = 'application/json; charset=utf-8';
    if (token !== null) h['authorization'] = secret(`Bearer ${token}`);
    return h;
  }

  #reply(r: HttpResponse): ApiReply {
    return {
      status: r.status,
      headers: r.headers,
      body: r.body,
      nextPage: nextPageOf(r.headers['link']),
    };
  }

  #redirect(
    eps: Endpoints,
    from: string,
    r: HttpResponse,
    method: HttpMethod,
    what: string,
    hops: number,
  ): Result<{ url: string; method: HttpMethod }> {
    const location = r.headers['location'];
    const fail = (why: string): Result<never> =>
      err(
        AppError.create({
          code: 'Io',
          message: {
            key: 'github.redirect',
            fallback: 'Refused a redirect from GitHub while {what}: {why}',
            params: { what, why },
          },
          details: { status: r.status },
        }),
      );
    if (location === undefined || hops > maxRedirects) return fail('no usable Location');
    let to: URL;
    try {
      to = new URL(location, from);
    } catch {
      return fail('malformed Location');
    }
    if (to.origin !== eps.origin) return fail('it leaves the API origin');
    // 301/302/303 turn other methods into GET only for non-idempotent browsers; the GitHub API uses
    // 301 for renamed repositories (GET) and 307/308 for the rest, which keep the method.
    const keep = r.status === 307 || r.status === 308;
    if (!keep && method !== 'GET' && method !== 'HEAD') return fail('it would change the method');
    return ok({ url: to.toString(), method });
  }

  #waitBeforeRetry(res: FailedResponse, msg: ApiMessage, attempt: number): number | undefined {
    if (isRateLimited(res, msg)) {
      const wait = retryAfterMs(res.headers, this.#deps.clock.now());
      return wait <= this.#retry.maxAutoWaitMs ? wait : undefined;
    }
    if (retryableStatuses.has(res.status)) {
      const header = res.headers['retry-after'];
      if (header !== undefined) {
        const wait = retryAfterMs(res.headers, this.#deps.clock.now());
        return wait <= this.#retry.maxAutoWaitMs ? wait : undefined;
      }
      return this.#backoff(attempt);
    }
    return undefined;
  }

  #backoff(attempt: number): number {
    return Math.min(this.#retry.maxDelayMs, this.#retry.baseDelayMs * 2 ** (attempt - 1));
  }

  #remaining(deadline: number | undefined, o?: CallOptions): Result<number | undefined> {
    if (deadline === undefined) return ok(undefined);
    const left = deadline - this.#deps.clock.monotonic();
    if (left <= 0) return err(AppError.timeout(o?.timeoutMs ?? 0));
    return ok(left);
  }

  async #sleep(
    ms: number,
    o: CallOptions | undefined,
    deadline: number | undefined,
  ): AsyncResult<void> {
    if (deadline !== undefined && this.#deps.clock.monotonic() + ms >= deadline)
      return err(AppError.timeout(o?.timeoutMs ?? 0));
    const signal = o?.signal;
    if (signal?.aborted === true) return err(abortReason(signal));
    return new Promise<Result<void>>((resolve) => {
      const pending: { timer?: Release } = {};
      const onAbort = (): void => {
        pending.timer?.release();
        if (signal !== undefined) resolve(err(abortReason(signal)));
      };
      signal?.addEventListener('abort', onAbort, { once: true });
      pending.timer = this.#deps.clock.setTimeout(() => {
        signal?.removeEventListener('abort', onAbort);
        resolve(ok(undefined));
      }, ms);
    });
  }
}

function noToken(what: string): AppError {
  return AppError.create({
    code: 'AuthFailed',
    message: {
      key: 'github.noToken',
      fallback: 'Signing in to GitHub is required for {what}.',
      params: { what },
    },
    details: { what },
  });
}

function badToken(what: string): AppError {
  return AppError.create({
    code: 'AuthFailed',
    message: {
      key: 'github.badToken',
      fallback:
        'The stored GitHub token is malformed (whitespace or control characters) while {what}.',
      params: { what },
    },
    details: { what },
  });
}
