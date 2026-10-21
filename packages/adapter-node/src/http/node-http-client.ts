/** `HttpClientPort` on undici. */
import { readFile } from 'node:fs/promises';

import { Agent, ProxyAgent, request as undiciRequest, type Dispatcher } from 'undici';

import {
  AppError,
  err,
  ok,
  type AsyncResult,
  type CallOptions,
  type Result,
} from '@git-averse/kernel';
import type { HttpClientPort, HttpMethod, HttpRequest, HttpResponse } from '@git-averse/ports';

import { callScope } from '../internal/call-scope.js';
import { errnoCode, isAbortError } from '../internal/node-errors.js';

/** Options of {@link NodeHttpClient}. */
export interface NodeHttpClientOptions {
  /** Sent as `User-Agent` unless the request sets one. */
  readonly userAgent: string;
  /** `http://` proxy URL (credentials allowed: `http://user:pass@host:port`); all requests tunnel through it. */
  readonly proxy?: string;
  /** Default deadline per request (including redirects and the body), default 30 000 ms. */
  readonly timeoutMs?: number;
  /** PEM file with additional trusted CA certificates. */
  readonly caFile?: string;
}

const maxRedirects = 10;
const redirectStatuses: ReadonlySet<number> = new Set([301, 302, 303, 307, 308]);
const credentialHeaders: ReadonlySet<string> = new Set([
  'authorization',
  'cookie',
  'proxy-authorization',
]);

function invalidUrl(url: string): AppError {
  return AppError.create({
    code: 'InvalidArgument',
    message: { key: 'error.http.invalidUrl', fallback: 'Invalid URL: {url}', params: { url } },
    details: { url },
  });
}

function ioError(key: string, fallback: string, url: string, cause?: unknown): AppError {
  const errno = errnoCode(cause);
  return AppError.create({
    code: 'Io',
    message: { key, fallback, params: { url } },
    retryable: true,
    details: { url, ...(errno === undefined ? {} : { errno }) },
    cause,
  });
}

function parseHttpUrl(raw: string, base?: string): Result<URL> {
  let url: URL;
  try {
    url = base === undefined ? new URL(raw) : new URL(raw, base);
  } catch {
    return err(invalidUrl(raw));
  }
  if (url.protocol !== 'http:' && url.protocol !== 'https:') return err(invalidUrl(raw));
  return ok(url);
}

function flattenHeaders(
  headers: Readonly<Record<string, string | string[] | undefined>>,
): Readonly<Record<string, string>> {
  const out: Record<string, string> = {};
  for (const [name, value] of Object.entries(headers)) {
    if (value === undefined) continue;
    out[name.toLowerCase()] = Array.isArray(value) ? value.join(', ') : value;
  }
  return out;
}

function concat(chunks: readonly Uint8Array[], total: number): Uint8Array {
  const out = new Uint8Array(total);
  let offset = 0;
  for (const c of chunks) {
    out.set(c, offset);
    offset += c.byteLength;
  }
  return out;
}

/**
 * HTTP(S) client with proxy and CA support.
 *
 * Redirects are followed by the adapter (at most 10), so `HttpResponse.url` is the final URL;
 * 303 (and 301/302 for POST) switch to GET without a body, and credential headers are dropped
 * when a redirect leaves the origin. The deadline (`o.timeoutMs`, else the constructor's
 * `timeoutMs`) covers the whole exchange including the body.
 */
export class NodeHttpClient implements HttpClientPort {
  readonly #opts: NodeHttpClientOptions;
  #dispatcher: Promise<Result<Dispatcher>> | undefined;
  #closed = false;

  constructor(opts: NodeHttpClientOptions) {
    this.#opts = opts;
  }

  /**
   * @returns Err with `InvalidArgument` for a malformed or non-HTTP URL, `Timeout`, `Cancelled`,
   * `Io` for network failures (`retryable`), too many redirects or a body above
   * `maxResponseBytes`.
   */
  async request(req: HttpRequest, o?: CallOptions): AsyncResult<HttpResponse> {
    const first = parseHttpUrl(req.url);
    if (!first.ok) return first;
    if (this.#closed) {
      return err(ioError('error.http.closed', 'The HTTP client is closed ({url}).', req.url));
    }
    const scope = callScope(o, undefined, this.#opts.timeoutMs ?? 30_000);
    try {
      const early = scope.aborted();
      if (early !== undefined) return err(early);
      const dispatcher = await this.#getDispatcher();
      if (!dispatcher.ok) return dispatcher;
      let url = first.value;
      let method: HttpMethod = req.method;
      let body = req.body;
      const headers = new Map<string, string>();
      for (const [k, v] of Object.entries(req.headers ?? {})) headers.set(k.toLowerCase(), v);
      if (!headers.has('user-agent')) headers.set('user-agent', this.#opts.userAgent);
      for (let redirects = 0; ; redirects++) {
        const res = await undiciRequest(url, {
          method,
          headers: Object.fromEntries(headers),
          ...(body === undefined ? {} : { body }),
          dispatcher: dispatcher.value,
          signal: scope.signal,
          maxRedirections: 0,
        });
        const location = res.headers['location'];
        if (
          req.followRedirects !== false &&
          redirectStatuses.has(res.statusCode) &&
          typeof location === 'string'
        ) {
          await res.body.dump();
          if (redirects >= maxRedirects) {
            return err(ioError('error.http.redirects', 'Too many redirects from {url}.', req.url));
          }
          const next = parseHttpUrl(location, url.href);
          if (!next.ok) return next;
          if (
            res.statusCode === 303 ||
            ((res.statusCode === 301 || res.statusCode === 302) && method === 'POST')
          ) {
            if (method !== 'HEAD') method = 'GET';
            body = undefined;
            headers.delete('content-type');
            headers.delete('content-length');
          }
          if (next.value.origin !== url.origin) {
            for (const h of credentialHeaders) headers.delete(h);
          }
          url = next.value;
          continue;
        }
        const limit = req.maxResponseBytes;
        const chunks: Uint8Array[] = [];
        let total = 0;
        for await (const chunk of res.body) {
          // undici yields Buffers; view them as plain Uint8Array.
          const bytes = chunk as Uint8Array; // Buffer extends Uint8Array
          total += bytes.byteLength;
          if (limit !== undefined && total > limit) {
            res.body.destroy();
            return err(
              ioError(
                'error.http.tooLarge',
                'The response from {url} exceeds the size limit.',
                url.href,
              ),
            );
          }
          chunks.push(bytes);
        }
        return ok({
          status: res.statusCode,
          headers: flattenHeaders(res.headers),
          body: concat(chunks, total),
          url: url.href,
        });
      }
    } catch (e: unknown) {
      const aborted = scope.aborted();
      if (aborted !== undefined) return err(aborted);
      if (isAbortError(e)) return err(AppError.cancelled());
      return err(ioError('error.http.network', 'The request to {url} failed.', req.url, e));
    } finally {
      scope.release();
    }
  }

  /** Closes pooled connections; later requests fail with `Io`. Idempotent, never throws. */
  async dispose(): Promise<void> {
    if (this.#closed) return;
    this.#closed = true;
    const d = await this.#dispatcher;
    if (d?.ok === true) await d.value.close().catch(() => undefined);
  }

  #getDispatcher(): Promise<Result<Dispatcher>> {
    this.#dispatcher ??= this.#createDispatcher();
    return this.#dispatcher;
  }

  async #createDispatcher(): Promise<Result<Dispatcher>> {
    let ca: string | undefined;
    if (this.#opts.caFile !== undefined) {
      try {
        ca = await readFile(this.#opts.caFile, 'utf8');
      } catch (e: unknown) {
        this.#dispatcher = undefined;
        return err(
          AppError.create({
            code: 'Io',
            message: {
              key: 'error.http.caFile',
              fallback: 'Could not read the CA file {path}.',
              params: { path: this.#opts.caFile },
            },
            details: { path: this.#opts.caFile },
            cause: e,
          }),
        );
      }
    }
    const tls = ca === undefined ? {} : { ca };
    if (this.#opts.proxy !== undefined) {
      const proxy = parseHttpUrl(this.#opts.proxy);
      if (!proxy.ok) return proxy;
      return ok(new ProxyAgent({ uri: proxy.value.href, requestTls: tls, proxyTls: tls }));
    }
    return ok(new Agent({ connect: tls }));
  }
}
