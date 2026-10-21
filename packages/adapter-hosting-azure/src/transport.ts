/**
 * HTTP transport of the Azure DevOps adapter: authentication, redirects, retry with backoff,
 * cancellation and error mapping. Everything above this file deals in JSON values and `Result`s.
 */
import {
  AppError,
  abortReason,
  err,
  ok,
  onAbort,
  secret,
  type AsyncResult,
  type CallOptions,
  type Logger,
  type Secret,
} from '@git-averse/kernel';
import type { ClockPort, HttpClientPort, HttpMethod, HttpResponse } from '@git-averse/ports';

import { errorFromFailure, isSignInResponse, rateLimitedError, readFailure } from './errors.js';
import type { AzureFailure } from './errors.js';
import { parseJson } from './json.js';

/** Retry policy: exponential backoff without jitter (no randomness source in this layer). */
export interface RetryPolicy {
  /** Retries after the first attempt. */
  readonly maxRetries: number;
  readonly baseDelayMs: number;
  readonly maxDelayMs: number;
  /** A `Retry-After` above this is not waited for; the rate-limit error is returned instead. */
  readonly maxRetryAfterMs: number;
}

/** Defaults: 3 retries at 250, 500, 1000 ms; waits for at most 10 s of `Retry-After`. */
export const defaultRetryPolicy: RetryPolicy = {
  maxRetries: 3,
  baseDelayMs: 250,
  maxDelayMs: 4000,
  maxRetryAfterMs: 10_000,
};

/** One request of the adapter. */
export interface AzureRequest {
  readonly method: HttpMethod;
  /** Absolute URL without the query. */
  readonly url: string;
  readonly query?: Readonly<Record<string, string | number | boolean | undefined>>;
  /** `api-version` (default `7.1`). */
  readonly apiVersion?: string;
  /** JSON-serialised request body. */
  readonly json?: unknown;
  /** Media type of the body (default `application/json`). */
  readonly contentType?: string;
  readonly accept?: string;
  readonly maxResponseBytes?: number;
  /** Safe to repeat after a lost response; default: GET, HEAD, PUT and DELETE. */
  readonly idempotent?: boolean;
  /** Statuses returned as `Ok` instead of being mapped to errors (e.g. 404 probes). */
  readonly acceptStatuses?: readonly number[];
  /** Operation-specific error mapping, tried before the generic one. */
  readonly onError?: (failure: AzureFailure) => AppError | undefined;
}

/** A successful reply. */
export interface AzureReply {
  readonly status: number;
  readonly headers: Readonly<Record<string, string>>;
  readonly body: Uint8Array;
  /** The body decoded as UTF-8. */
  text(): string;
  /** The body parsed as JSON; `undefined` when empty or malformed. */
  json(): unknown;
}

/** Dependencies of the transport. */
export interface TransportDeps {
  readonly http: HttpClientPort;
  readonly clock: ClockPort;
  readonly logger: Logger;
  token(o?: CallOptions): AsyncResult<Secret | null>;
  readonly retry?: RetryPolicy;
}

const defaultMaxBytes = 16 * 1024 * 1024;
const maxRedirects = 3;

/** An Entra ID access token (a JWT) is sent as Bearer; everything else is a PAT (Basic). */
export function isJwt(token: string): boolean {
  return /^eyJ[\w-]+\.[\w-]+\.[\w-]*$/.test(token);
}

/** The `Authorization` header value for `token`, branded so it is never logged. */
export function authorization(token: string): Secret {
  if (isJwt(token)) return secret(`Bearer ${token}`);
  const bytes = new TextEncoder().encode(`:${token}`);
  let binary = '';
  for (const b of bytes) binary += String.fromCharCode(b);
  return secret(`Basic ${btoa(binary)}`);
}

function withQuery(url: string, query: AzureRequest['query'], apiVersion: string): string {
  const parts: string[] = [];
  for (const [k, v] of Object.entries(query ?? {})) {
    if (v === undefined) continue;
    // `$top`-style keys keep their `$`; values are always encoded.
    parts.push(`${encodeURIComponent(k).replace(/%24/g, '$')}=${encodeURIComponent(String(v))}`);
  }
  parts.push(`api-version=${encodeURIComponent(apiVersion)}`);
  return `${url}?${parts.join('&')}`;
}

function isRedirect(status: number): boolean {
  return status === 301 || status === 302 || status === 303 || status === 307 || status === 308;
}

function sameHost(a: string, b: string): boolean {
  try {
    return new URL(a).host === new URL(b).host;
  } catch (e: unknown) {
    if (e instanceof TypeError) return false;
    throw e;
  }
}

/** Talks to one Azure DevOps host on behalf of one account. */
export class AzureTransport {
  readonly #d: TransportDeps;
  readonly #retry: RetryPolicy;

  constructor(deps: TransportDeps) {
    this.#d = deps;
    this.#retry = deps.retry ?? defaultRetryPolicy;
  }

  /** Whether the connection has a token (anonymous access reads public projects only). */
  async hasToken(o?: CallOptions): AsyncResult<boolean> {
    const t = await this.#d.token(o);
    return t.ok ? ok(t.value !== null) : t;
  }

  /**
   * Performs `req` with retries.
   *
   * @returns Err with `AuthFailed`, `NotFound`, `InvalidArgument`, `PreconditionFailed`, retryable
   * `Io` (network, 5xx, rate limit with `details.retryAfterMs`), or `Cancelled`/`Timeout` when
   * `o.signal` aborted.
   */
  async request(req: AzureRequest, o?: CallOptions): AsyncResult<AzureReply> {
    const signal = o?.signal;
    const aborted = (): AppError | undefined =>
      signal?.aborted === true ? abortReason(signal) : undefined;
    const first = aborted();
    if (first !== undefined) return err(first);

    const idempotent =
      req.idempotent ??
      (req.method === 'GET' ||
        req.method === 'HEAD' ||
        req.method === 'PUT' ||
        req.method === 'DELETE');
    const target = withQuery(req.url, req.query, req.apiVersion ?? '7.1');
    const body = req.json === undefined ? undefined : JSON.stringify(req.json);

    for (let attempt = 0; ; attempt++) {
      const token = await this.#d.token(o);
      if (!token.ok) return token;
      const headers: Record<string, string | Secret> = {
        accept: req.accept ?? 'application/json',
        // Azure answers 401 with a sign-in page for browsers; this header asks for plain errors.
        'x-tfs-fedauthredirect': 'Suppress',
        ...(body === undefined ? {} : { 'content-type': req.contentType ?? 'application/json' }),
        ...(token.value === null ? {} : { authorization: authorization(token.value) }),
      };
      const sent = await this.#send(target, req, headers, body, o);
      const gone = aborted();
      if (gone !== undefined) return err(gone);

      let failure: AppError;
      let retryAfterMs: number | undefined;
      let transient = false;
      if (!sent.ok) {
        // Network-level failure of the HttpClientPort (or an abort it observed).
        if (sent.error.code === 'Cancelled' || sent.error.code === 'Timeout') return sent;
        failure = sent.error;
        transient = sent.error.retryable;
      } else {
        const res = sent.value;
        const accepted = req.acceptStatuses?.includes(res.status) === true;
        if (res.status >= 200 && res.status < 300 && res.status !== 203) return ok(toReply(res));
        if (accepted) return ok(toReply(res));
        const text = new TextDecoder().decode(res.body);
        const f = readFailure(res.status, res.headers, text);
        if (isSignInResponse(res.status, res.headers)) {
          return err(errorFromFailure({ ...f, status: 401 }, 1000));
        }
        if (res.status === 429) {
          retryAfterMs = Math.round((f.retryAfterSeconds ?? this.#backoff(attempt) / 1000) * 1000);
          failure = rateLimitedError(retryAfterMs, f);
          transient = true;
        } else {
          failure = req.onError?.(f) ?? errorFromFailure(f, this.#backoff(attempt));
          // 502/503/504 are retried for idempotent requests; 500 only for reads.
          transient =
            idempotent &&
            (res.status === 502 ||
              res.status === 503 ||
              res.status === 504 ||
              (res.status === 500 && req.method === 'GET'));
          if (failure.code === 'Io' && failure.details['reason'] === 'rateLimited') {
            retryAfterMs = Number(failure.details['retryAfterMs']);
            transient = true;
          }
        }
      }

      const canRetry =
        attempt < this.#retry.maxRetries &&
        (retryAfterMs !== undefined ||
          (transient && idempotent) ||
          (!sent.ok && sent.error.retryable && idempotent));
      if (!canRetry) return err(failure);
      const delay = retryAfterMs ?? this.#backoff(attempt);
      if (retryAfterMs !== undefined && retryAfterMs > this.#retry.maxRetryAfterMs)
        return err(failure);
      this.#d.logger.debug('azure.retry', {
        attempt: attempt + 1,
        delayMs: delay,
        method: req.method,
      });
      await this.sleep(delay, signal);
      const cancelled = aborted();
      if (cancelled !== undefined) return err(cancelled);
    }
  }

  #backoff(attempt: number): number {
    return Math.min(this.#retry.maxDelayMs, this.#retry.baseDelayMs * 2 ** attempt);
  }

  async #send(
    firstUrl: string,
    req: AzureRequest,
    headers: Record<string, string | Secret>,
    body: string | undefined,
    o: CallOptions | undefined,
  ): AsyncResult<HttpResponse> {
    let url = firstUrl;
    for (let hop = 0; ; hop++) {
      const res = await this.#d.http.request(
        {
          method: req.method,
          url,
          headers,
          ...(body === undefined ? {} : { body }),
          maxResponseBytes: req.maxResponseBytes ?? defaultMaxBytes,
          followRedirects: false,
        },
        o === undefined ? undefined : stripTimeout(o),
      );
      if (!res.ok) return res;
      const { status, headers: rh } = res.value;
      const location = rh['location'];
      if (!isRedirect(status) || location === undefined || isSignInResponse(status, rh)) return res;
      // Only follow redirects within the same host, so the credential never leaves it.
      let next: string;
      try {
        next = new URL(location, url).toString();
      } catch (e: unknown) {
        if (e instanceof TypeError) return res;
        throw e;
      }
      if (hop >= maxRedirects || !sameHost(next, url)) {
        return err(
          AppError.create({
            code: 'Io',
            message: {
              key: 'hosting.azure.redirect',
              fallback: 'Azure DevOps redirected the request somewhere unexpected.',
            },
            details: { status },
          }),
        );
      }
      url = next;
    }
  }

  /** Waits `ms` of clock time; resolves early when `signal` aborts (the caller then checks it). */
  sleep(ms: number, signal: AbortSignal | undefined): Promise<void> {
    if (signal?.aborted === true) return Promise.resolve();
    return new Promise<void>((resolve) => {
      const timer = this.#d.clock.setTimeout(() => {
        sub?.release();
        resolve();
      }, ms);
      const sub =
        signal === undefined
          ? undefined
          : onAbort(signal, () => {
              timer.release();
              resolve();
            });
    });
  }
}

function stripTimeout(o: CallOptions): CallOptions {
  // The deadline is enforced once per public call (see `withScope`), not per HTTP attempt.
  return {
    ...(o.signal === undefined ? {} : { signal: o.signal }),
    ...(o.priority === undefined ? {} : { priority: o.priority }),
    ...(o.correlationId === undefined ? {} : { correlationId: o.correlationId }),
  };
}

function toReply(res: HttpResponse): AzureReply {
  return {
    status: res.status,
    headers: res.headers,
    body: res.body,
    text: () => new TextDecoder().decode(res.body),
    json: () => (res.body.length === 0 ? undefined : parseJson(new TextDecoder().decode(res.body))),
  };
}
