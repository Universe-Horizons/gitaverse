/**
 * The HTTP layer of the adapter: authentication, same-origin redirect handling, retry with
 * backoff for idempotent requests, and decoding. Nothing here knows Bitbucket resources.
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
  type Result,
  type Secret,
} from '@git-averse/kernel';
import type { HttpMethod, HttpRequest, HttpResponse } from '@git-averse/ports';

import { errorFromResponse, isRateLimited, retryAfterMs } from './errors.js';
import { parseJson } from './json.js';
import type { ProviderContext } from './provider-types.js';

/** Default API root of Bitbucket Cloud. */
export const DEFAULT_API_BASE = 'https://api.bitbucket.org/2.0';

const MAX_ATTEMPTS = 3;
const BACKOFF_BASE_MS = 200;
const BACKOFF_FACTOR = 4;
/** A server-requested wait longer than this is reported instead of slept through. */
const MAX_INLINE_WAIT_MS = 5000;
const MAX_REDIRECTS = 5;
/** Default and diff-specific response caps. */
export const MAX_JSON_BYTES = 16 * 1024 * 1024;
export const MAX_DIFF_BYTES = 64 * 1024 * 1024;

const b64 = 'ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/';

/** Standard base64 of the UTF-8 bytes of `text` (no Node `Buffer`). */
export function base64Utf8(text: string): string {
  const bytes = new TextEncoder().encode(text);
  let out = '';
  for (let i = 0; i < bytes.length; i += 3) {
    const a = bytes[i] ?? 0;
    const b = bytes[i + 1];
    const c = bytes[i + 2];
    const n = (a << 16) | ((b ?? 0) << 8) | (c ?? 0);
    out += b64.charAt((n >> 18) & 63) + b64.charAt((n >> 12) & 63);
    out += b === undefined ? '=' : b64.charAt((n >> 6) & 63);
    out += c === undefined ? '=' : b64.charAt(n & 63);
  }
  return out;
}

/**
 * The `Authorization` header for a stored token. A token containing `:` is an app password
 * (`username:app_password`, HTTP Basic); anything else is an OAuth access token (Bearer).
 * The returned value is registered as a {@link Secret} so logs and errors never show it.
 */
export function authorization(token: Secret): Secret {
  const raw: string = token;
  return secret(raw.includes(':') ? `Basic ${base64Utf8(raw)}` : `Bearer ${raw}`);
}

/** One request of the adapter. `url` is absolute and must be on the API origin. */
export interface ApiRequest {
  readonly method: HttpMethod;
  readonly url: string;
  readonly body?: string;
  readonly contentType?: string;
  readonly accept?: string;
  readonly maxBytes?: number;
  /** Retry transient failures (default: GET and HEAD only). */
  readonly retry?: boolean;
}

/** Query parameter values; arrays repeat the key, `undefined` drops it. */
export type Query = Readonly<Record<string, string | number | readonly string[] | undefined>>;

/** The authenticated HTTP client of one provider connection. */
export class BitbucketApi {
  readonly #ctx: ProviderContext;
  readonly #base: URL;

  constructor(ctx: ProviderContext, baseUrl: string = DEFAULT_API_BASE) {
    this.#ctx = ctx;
    this.#base = new URL(baseUrl.replace(/\/+$/, ''));
  }

  /** The API root without a trailing slash. */
  get root(): string {
    return this.#base.href.replace(/\/+$/, '');
  }

  /** Builds an API URL from already-encoded path segments and a query. */
  url(path: string, query: Query = {}): string {
    const u = new URL(`${this.root}${path}`);
    for (const [k, v] of Object.entries(query)) {
      if (v === undefined) continue;
      if (typeof v === 'object') for (const item of v) u.searchParams.append(k, item);
      else u.searchParams.append(k, String(v));
    }
    return u.href;
  }

  /** Whether `candidate` is under the API root (same origin, path prefix). */
  isApiUrl(candidate: string): boolean {
    let u: URL;
    try {
      u = new URL(candidate);
    } catch {
      return false;
    }
    return (
      u.origin === this.#base.origin &&
      u.username === '' &&
      u.password === '' &&
      (u.pathname === this.#base.pathname || u.pathname.startsWith(`${this.#base.pathname}/`))
    );
  }

  /** A short label for diagnostics: method and path without query or origin. */
  label(req: ApiRequest): string {
    let path = req.url;
    try {
      path = new URL(req.url).pathname;
    } catch {
      /* keep the raw text */
    }
    return `${req.method} ${path}`;
  }

  /** Sleeps on the clock; `Err` when the signal aborts first. */
  async sleep(ms: number, o?: CallOptions): Promise<Result<void>> {
    const signal = o?.signal;
    if (signal?.aborted === true) return err(abortReason(signal));
    return new Promise<Result<void>>((resolve) => {
      let abortHandle: { release(): void } | undefined;
      const timer = this.#ctx.clock.setTimeout(() => {
        abortHandle?.release();
        resolve(ok(undefined));
      }, ms);
      if (signal !== undefined) {
        abortHandle = onAbort(signal, () => {
          timer.release();
          resolve(err(abortReason(signal)));
        });
      }
    });
  }

  async #headers(
    req: ApiRequest,
    o: CallOptions | undefined,
  ): AsyncResult<Record<string, string | Secret>> {
    const headers: Record<string, string | Secret> = {
      accept: req.accept ?? 'application/json',
      'user-agent': 'git-averse',
    };
    if (req.contentType !== undefined) headers['content-type'] = req.contentType;
    const token = await this.#ctx.token(o);
    if (!token.ok) return token;
    if (token.value !== null) headers['authorization'] = authorization(token.value);
    return ok(headers);
  }

  /**
   * Sends one request. Any HTTP status is `Ok` (after retries); transport failures,
   * cancellation, a refused redirect and token errors are `Err`. Redirects are followed only for
   * GET/HEAD and only within the API origin, so credentials never leave it.
   */
  async raw(req: ApiRequest, o?: CallOptions): AsyncResult<HttpResponse> {
    if (!this.isApiUrl(req.url)) {
      return err(
        AppError.create({
          code: 'InvalidArgument',
          message: {
            key: 'hosting.bitbucketCloud.foreignUrl',
            fallback: 'The URL is not on the Bitbucket Cloud API.',
          },
        }),
      );
    }
    const retry = req.retry ?? (req.method === 'GET' || req.method === 'HEAD');
    const attempts = retry ? MAX_ATTEMPTS : 1;
    let last: Result<HttpResponse> | undefined;
    for (let attempt = 1; attempt <= attempts; attempt++) {
      if (o?.signal?.aborted === true) return err(abortReason(o.signal));
      last = await this.#once(req, o);
      if (attempt === attempts) break;
      let wait: number | undefined;
      if (!last.ok) {
        if (last.error.code !== 'Io' || !last.error.retryable) break;
        wait = BACKOFF_BASE_MS * BACKOFF_FACTOR ** (attempt - 1);
      } else if (isRateLimited(last.value) || [502, 503, 504].includes(last.value.status)) {
        const asked = retryAfterMs(last.value.headers, this.#ctx.clock.now());
        if (asked !== undefined && asked > MAX_INLINE_WAIT_MS) break;
        if (isRateLimited(last.value) && asked === undefined) break;
        wait = asked ?? BACKOFF_BASE_MS * BACKOFF_FACTOR ** (attempt - 1);
      } else {
        break;
      }
      this.#ctx.logger.debug('bitbucket request retry', {
        request: this.label(req),
        attempt,
        waitMs: wait,
      });
      const slept = await this.sleep(wait, o);
      if (!slept.ok) return slept;
    }
    return (
      last ??
      err(
        AppError.create({
          code: 'Internal',
          message: { key: 'error.internal', fallback: 'No attempt was made.' },
        }),
      )
    );
  }

  async #once(req: ApiRequest, o: CallOptions | undefined): AsyncResult<HttpResponse> {
    const headers = await this.#headers(req, o);
    if (!headers.ok) return headers;
    let url = req.url;
    for (let hop = 0; hop <= MAX_REDIRECTS; hop++) {
      const out: HttpRequest = {
        method: req.method,
        url,
        headers: headers.value,
        followRedirects: false,
        maxResponseBytes: req.maxBytes ?? MAX_JSON_BYTES,
        ...(req.body === undefined ? {} : { body: req.body }),
      };
      const res = await this.#ctx.http.request(out, o);
      if (!res.ok) return res;
      const status = res.value.status;
      const location = res.value.headers['location'];
      if (![301, 302, 303, 307, 308].includes(status) || location === undefined) return res;
      if (req.method !== 'GET' && req.method !== 'HEAD') return res;
      let next: string;
      try {
        next = new URL(location, url).href;
      } catch {
        return res;
      }
      if (!this.isApiUrl(next)) {
        return err(
          AppError.create({
            code: 'Io',
            retryable: false,
            message: {
              key: 'hosting.bitbucketCloud.foreignRedirect',
              fallback: 'Refused a redirect away from the Bitbucket Cloud API.',
            },
            details: { status },
          }),
        );
      }
      url = next;
    }
    return err(
      AppError.create({
        code: 'Io',
        retryable: false,
        message: {
          key: 'hosting.bitbucketCloud.redirectLoop',
          fallback: 'Too many redirects from Bitbucket Cloud.',
        },
      }),
    );
  }

  /** `raw` plus mapping of non-2xx answers to errors. */
  async ok(req: ApiRequest, o?: CallOptions): AsyncResult<HttpResponse> {
    const res = await this.raw(req, o);
    if (!res.ok) return res;
    if (res.value.status < 200 || res.value.status >= 300) {
      return err(errorFromResponse(res.value, this.#ctx.clock.now(), this.label(req)));
    }
    return res;
  }

  /** `ok` plus JSON decoding; an empty or malformed body is `ParseError`. */
  async json(req: ApiRequest, o?: CallOptions): AsyncResult<unknown> {
    const res = await this.ok(req, o);
    if (!res.ok) return res;
    const value = parseJson(res.value.body);
    if (value === undefined) return err(this.parseError(req));
    return ok(value);
  }

  /** The error for a response that is not what Bitbucket documents. */
  parseError(req: ApiRequest, what = 'an unexpected response'): AppError {
    return AppError.create({
      code: 'ParseError',
      message: {
        key: 'hosting.bitbucketCloud.parse',
        fallback: 'Bitbucket Cloud sent {what}.',
        params: { what },
      },
      details: { request: this.label(req) },
    });
  }

  /** `POST`/`PUT` with a JSON body. */
  async send(
    method: 'POST' | 'PUT' | 'DELETE',
    url: string,
    body: unknown,
    o?: CallOptions,
  ): AsyncResult<unknown> {
    const req: ApiRequest = {
      method,
      url,
      ...(body === undefined
        ? {}
        : { body: JSON.stringify(body), contentType: 'application/json' }),
    };
    const res = await this.ok(req, o);
    if (!res.ok) return res;
    if (res.value.status === 204 || res.value.body.length === 0) return ok(undefined);
    const value = parseJson(res.value.body);
    if (value === undefined) return err(this.parseError(req));
    return ok(value);
  }
}
