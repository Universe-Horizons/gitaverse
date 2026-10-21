/**
 * The HTTP layer of the adapter: authentication, error mapping, retry with backoff.
 *
 * - The token goes into an `Authorization: Bearer` header only (a `Secret`, never logged).
 * - Redirects are never followed (a redirect would carry the token to another place); a redirect
 *   to a login page is `AuthFailed`, any other redirect an `Io` error naming the problem.
 * - GET/HEAD are retried (network errors, 502/503/504, 429); other methods only on 429, which the
 *   server answers without having processed the request. Waits above `maxRetryWaitMs` are not
 *   taken: the rate-limit error is returned at once so the circuit breaker can act on it.
 */
import { type AppError, err, ok, secret, type CallOptions, type Result } from '@git-averse/kernel';
import type { HttpMethod, HttpResponse } from '@git-averse/ports';

import type { ProviderContext } from './ports.js';
import {
  familyUrl,
  queryString,
  resolveServerBase,
  type ApiFamily,
  type ServerBase,
} from './urls.js';
import { abortedResult, asRec, dcError, optStr, sleep, truncate, type Rec } from './util.js';

/** Tunables of the retry behaviour. */
export interface RetryOptions {
  /** Total tries per request including the first (default 3). */
  readonly maxAttempts: number;
  /** First backoff delay; doubles each retry (default 250). */
  readonly baseDelayMs: number;
  /** Longest server-requested wait still taken (default 10 000). */
  readonly maxRetryWaitMs: number;
  /** Fallback `retryAfterMs` when a 429 carries no hint (default 30 000). */
  readonly defaultRateLimitMs: number;
}

/** Defaults of {@link RetryOptions}. */
export const defaultRetry: RetryOptions = Object.freeze({
  maxAttempts: 3,
  baseDelayMs: 250,
  maxRetryWaitMs: 10_000,
  defaultRateLimitMs: 30_000,
});

/** One REST request. */
export interface DcRequest {
  readonly method: HttpMethod;
  readonly family?: ApiFamily;
  /** Path below the family root, starting with `/`, already percent-encoded. */
  readonly path: string;
  readonly query?: Readonly<Record<string, string | number | undefined>>;
  readonly body?: unknown;
  readonly accept?: 'json' | 'text';
  readonly maxResponseBytes?: number;
  /** Treat this status as a normal answer (returned, not an error). */
  readonly allowStatus?: readonly number[];
}

/** A successful response with its body decoded as text. */
export interface DcResponse {
  readonly status: number;
  readonly headers: Readonly<Record<string, string>>;
  readonly text: string;
}

const defaultMaxBytes = 16 * 1024 * 1024;
const defaultTimeoutMs = 30_000;
const bodyExcerpt = 300;
const decoder = new TextDecoder('utf-8');

/** Retry-After in seconds or as an HTTP date, in ms; `undefined` when absent or unusable. */
export function parseRetryAfter(value: string | undefined, nowMs: number): number | undefined {
  if (value === undefined) return undefined;
  const v = value.trim();
  if (/^\d{1,9}$/.test(v)) return Number(v) * 1000;
  const at = /[a-z]/i.test(v) ? Date.parse(v) : Number.NaN;
  return Number.isNaN(at) ? undefined : Math.max(0, at - nowMs);
}

/** Epoch seconds or milliseconds of a rate-limit reset header, as a wait in ms. */
export function parseResetHeader(value: string | undefined, nowMs: number): number | undefined {
  if (value === undefined || !/^\d{1,16}$/.test(value.trim())) return undefined;
  const n = Number(value);
  const at = n > 1e12 ? n : n * 1000;
  return Math.max(0, at - nowMs);
}

/** Authenticated access to one Data Center server. */
export class DcClient {
  readonly #ctx: ProviderContext;
  readonly #retry: RetryOptions;
  readonly #base: Result<ServerBase>;

  constructor(ctx: ProviderContext, retry: Partial<RetryOptions> = {}) {
    this.#ctx = ctx;
    this.#retry = { ...defaultRetry, ...retry };
    this.#base = resolveServerBase(ctx.host, ctx.baseUrl);
  }

  /** The server root URL (web UI base), or the configuration error. */
  root(): Result<string> {
    return this.#base.ok ? ok(this.#base.value.root) : this.#base;
  }

  /** Performs the request; `Ok` only for 2xx (or an `allowStatus` status). */
  async send(req: DcRequest, o?: CallOptions): Promise<Result<DcResponse>> {
    const early = abortedResult(o?.signal);
    if (early !== undefined) return early;
    if (!this.#base.ok) return this.#base;
    const family = req.family ?? 'api';
    const url = `${familyUrl(this.#base.value.root, family, req.path)}${queryString(req.query ?? {})}`;
    const idempotent = req.method === 'GET' || req.method === 'HEAD';
    for (let attempt = 1; ; attempt++) {
      const outcome = await this.#once(req, url, o);
      const last = attempt >= this.#retry.maxAttempts;
      if (outcome.kind === 'done') return outcome.result;
      const retryable = outcome.rateLimited || idempotent;
      const wait = outcome.waitMs ?? this.#retry.baseDelayMs * 2 ** (attempt - 1);
      if (last || !retryable || wait > this.#retry.maxRetryWaitMs) return err(outcome.error);
      this.#ctx.logger.debug('bitbucketDc retry', {
        method: req.method,
        path: req.path,
        attempt,
        waitMs: wait,
      });
      const slept = await sleep(this.#ctx.clock, wait, o?.signal);
      if (!slept.ok) return slept;
    }
  }

  /** `send` plus JSON parsing of the body. */
  async json(req: DcRequest, o?: CallOptions): Promise<Result<unknown>> {
    const r = await this.send({ ...req, accept: 'json' }, o);
    if (!r.ok) return r;
    if (r.value.text.trim() === '') return ok(undefined);
    try {
      // JSON.parse is typed `any`; the value is narrowed by the mappers.
      return ok(JSON.parse(r.value.text) as unknown);
    } catch (e: unknown) {
      if (e instanceof SyntaxError) {
        return err(
          dcError('Io', 'badJson', 'Bitbucket sent a response that is not valid JSON.', {
            path: req.path,
          }),
        );
      }
      throw e;
    }
  }

  async #once(
    req: DcRequest,
    url: string,
    o: CallOptions | undefined,
  ): Promise<
    | { readonly kind: 'done'; readonly result: Result<DcResponse> }
    | {
        readonly kind: 'retry';
        readonly error: AppError;
        readonly rateLimited: boolean;
        readonly waitMs?: number;
      }
  > {
    const token = await this.#ctx.token(o);
    if (!token.ok) return { kind: 'done', result: token };
    const headers: Record<string, string | ReturnType<typeof secret>> = {
      accept: req.accept === 'text' ? 'text/plain, */*;q=0.1' : 'application/json',
      'user-agent': 'git-averse',
      // Bitbucket rejects POST/PUT/DELETE from "browser-like" agents without this opt-out.
      'x-atlassian-token': 'no-check',
    };
    if (token.value !== null) headers['authorization'] = secret(`Bearer ${token.value}`);
    let body: string | undefined;
    if (req.body !== undefined) {
      body = JSON.stringify(req.body);
      headers['content-type'] = 'application/json';
    }
    const callOpts: CallOptions = {
      timeoutMs: o?.timeoutMs ?? defaultTimeoutMs,
      ...(o?.signal === undefined ? {} : { signal: o.signal }),
      ...(o?.priority === undefined ? {} : { priority: o.priority }),
      ...(o?.correlationId === undefined ? {} : { correlationId: o.correlationId }),
    };
    const res = await this.#ctx.http.request(
      {
        method: req.method,
        url,
        headers,
        ...(body === undefined ? {} : { body }),
        maxResponseBytes: req.maxResponseBytes ?? defaultMaxBytes,
        followRedirects: false,
      },
      callOpts,
    );
    if (!res.ok) {
      const e = res.error;
      if (e.code === 'Io' && e.retryable) return { kind: 'retry', error: e, rateLimited: false };
      return { kind: 'done', result: res };
    }
    const response = res.value;
    this.#ctx.logger.debug('bitbucketDc response', {
      method: req.method,
      path: req.path,
      status: response.status,
    });
    if (
      (response.status >= 200 && response.status < 300) ||
      req.allowStatus?.includes(response.status) === true
    ) {
      return {
        kind: 'done',
        result: ok({
          status: response.status,
          headers: response.headers,
          text: decoder.decode(response.body),
        }),
      };
    }
    return this.#failure(req, response);
  }

  #failure(
    req: DcRequest,
    res: HttpResponse,
  ):
    | { readonly kind: 'done'; readonly result: Result<never> }
    | {
        readonly kind: 'retry';
        readonly error: AppError;
        readonly rateLimited: boolean;
        readonly waitMs?: number;
      } {
    const info = parseErrorBody(res.body);
    const base = {
      status: res.status,
      endpoint: `${req.method} ${req.path}`,
      ...(info.exceptionName === undefined ? {} : { exceptionName: info.exceptionName }),
    };
    const summary = truncate(info.message ?? '', bodyExcerpt);
    const fallback = `Bitbucket answered ${res.status}${summary === '' ? '' : `: ${summary}`}`;
    const done = (e: AppError): { readonly kind: 'done'; readonly result: Result<never> } => ({
      kind: 'done',
      result: err(e),
    });
    const s = res.status;
    if (s === 401) {
      return done(dcError('AuthFailed', 'auth', fallback, base));
    }
    if (s === 429) {
      const now = this.#ctx.clock.now();
      const wait =
        parseRetryAfter(res.headers['retry-after'], now) ??
        parseResetHeader(res.headers['x-ratelimit-reset'], now) ??
        this.#retry.defaultRateLimitMs;
      const error = dcError(
        'Io',
        'rateLimited',
        'Bitbucket is rate limiting requests.',
        { ...base, reason: 'rateLimited', retryAfterMs: wait },
        true,
      );
      return { kind: 'retry', error, rateLimited: true, waitMs: wait };
    }
    if (s === 403) {
      return done(dcError('AuthFailed', 'forbidden', fallback, base));
    }
    if (s === 404) return done(dcError('NotFound', 'notFound', fallback, base));
    if (s === 409) {
      const reason = conflictReason(info.exceptionName);
      const vetoes = info.vetoes.length === 0 ? {} : { vetoes: info.vetoes };
      return done(
        dcError('PreconditionFailed', 'conflict', fallback, { ...base, reason, ...vetoes }),
      );
    }
    if (s === 400 || s === 413 || s === 422) {
      return done(dcError('InvalidArgument', 'invalid', fallback, base));
    }
    if (s === 502 || s === 503 || s === 504) {
      const retryAfter = parseRetryAfter(res.headers['retry-after'], this.#ctx.clock.now());
      const error = dcError('Io', 'unavailable', fallback, base, true);
      return {
        kind: 'retry',
        error,
        rateLimited: false,
        ...(retryAfter === undefined ? {} : { waitMs: retryAfter }),
      };
    }
    if (s >= 500) {
      return done(dcError('Io', 'server', fallback, base, true));
    }
    if (s >= 300 && s < 400) {
      const location = res.headers['location'] ?? '';
      if (/\/(?:login|j_atl_security_check|plugins\/servlet\/login)/i.test(location)) {
        return done(
          dcError('AuthFailed', 'loginRedirect', 'Bitbucket redirected to its login page.', base),
        );
      }
      return done(
        dcError(
          'Io',
          'redirect',
          `Bitbucket answered a redirect (${s}); check the configured base URL.`,
          base,
        ),
      );
    }
    return done(dcError('Io', 'status', fallback, base));
  }
}

interface ErrorInfo {
  readonly message?: string;
  readonly exceptionName?: string;
  readonly vetoes: readonly string[];
}

/** First error of a `{ errors: [{ message, exceptionName, vetoes }] }` body, when it is one. */
export function parseErrorBody(body: Uint8Array): ErrorInfo {
  if (body.length === 0 || body.length > 1_000_000) return { vetoes: [] };
  let parsed: unknown;
  try {
    parsed = JSON.parse(decoder.decode(body));
  } catch (e: unknown) {
    if (e instanceof SyntaxError)
      return { message: truncate(decoder.decode(body).trim(), bodyExcerpt), vetoes: [] };
    throw e;
  }
  const errors = asRec(parsed)?.['errors'];
  // `errors` is a JSON array (checked); its elements are narrowed by asRec.
  const first: Rec | undefined = Array.isArray(errors) ? asRec(errors[0] as unknown) : undefined;
  if (first === undefined) return { vetoes: [] };
  const message = optStr(first, 'message');
  const exceptionName = optStr(first, 'exceptionName');
  const rawVetoes = first['vetoes'];
  const vetoes = Array.isArray(rawVetoes)
    ? rawVetoes
        .slice(0, 10)
        // elements of a JSON array are `any`; asRec narrows them.
        .map((v) => optStr(asRec(v as unknown), 'summaryMessage'))
        .filter((v): v is string => v !== undefined)
        .map((v) => truncate(v, 200))
    : [];
  return {
    ...(message === undefined ? {} : { message }),
    ...(exceptionName === undefined ? {} : { exceptionName }),
    vetoes,
  };
}

/** The `PreconditionFailed` reason of a 409 by the server's exception class. */
export function conflictReason(exceptionName: string | undefined): string {
  const n = exceptionName ?? '';
  if (/Draft/i.test(n)) return 'draft';
  if (/Duplicate|Exist/i.test(n)) return 'alreadyExists';
  if (/OutOfDate/i.test(n)) return 'headChanged';
  if (/Veto|State|Merge|Conflict.*Pull|Pull.*Conflict/i.test(n)) return 'notMergeable';
  return 'conflict';
}
