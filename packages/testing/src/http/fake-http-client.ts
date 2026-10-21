/** Routed {@link HttpClientPort}: canned responses per URL pattern, every request recorded. */
import { ok, type AsyncResult, type CallOptions, type Result } from '@git-averse/kernel';
import type { HttpClientPort, HttpMethod, HttpRequest, HttpResponse } from '@git-averse/ports';

import { toBytes } from '../internal/bytes.js';
import { abortedErr, fakeErr, toAppError, type ErrorLike } from '../internal/errors.js';

/** Which requests a route serves: exact URL, URL pattern, method + URL, or a predicate. */
export type HttpMatcher =
  | string
  | RegExp
  | { readonly method?: HttpMethod; readonly url: string | RegExp }
  | ((req: HttpRequest) => boolean);

/** A canned response; `headers` names are lower-cased, `url` defaults to the request URL. */
export interface FakeHttpResponse {
  readonly status: number;
  readonly headers?: Readonly<Record<string, string>>;
  readonly body?: Uint8Array | string;
  readonly url?: string;
}

/** What a route answers: a response, an error (`Io`, `Timeout`, ...) or a function of the request. */
export type HttpRouteAnswer =
  | FakeHttpResponse
  | { readonly error: ErrorLike }
  | ((req: HttpRequest) => FakeHttpResponse | { readonly error: ErrorLike });

interface Route {
  readonly matcher: HttpMatcher;
  readonly answer: HttpRouteAnswer;
}

function urlMatches(pattern: string | RegExp, url: string): boolean {
  if (typeof pattern === 'string') return pattern === url;
  pattern.lastIndex = 0;
  return pattern.test(url);
}

function matches(m: HttpMatcher, req: HttpRequest): boolean {
  if (typeof m === 'function') return m(req);
  if (typeof m === 'string' || m instanceof RegExp) return urlMatches(m, req.url);
  return (m.method === undefined || m.method === req.method) && urlMatches(m.url, req.url);
}

function isError(
  a: FakeHttpResponse | { readonly error: ErrorLike },
): a is { readonly error: ErrorLike } {
  return 'error' in a;
}

/**
 * Serves requests from routes; the most recently added matching route wins, so a test can
 * override a default route. An unmatched request is `Err(Io)` (like a refused connection) and
 * is listed by {@link FakeHttpClient.unmatched}. A malformed or non-http(s) URL is
 * `InvalidArgument`; a body above `maxResponseBytes` is `Io`; an aborted signal `Cancelled`.
 */
export class FakeHttpClient implements HttpClientPort {
  readonly #routes: Route[] = [];
  readonly #requests: HttpRequest[] = [];
  readonly #unmatched: HttpRequest[] = [];

  /** Adds a route. */
  route(matcher: HttpMatcher, response: HttpRouteAnswer): void {
    this.#routes.push({ matcher, answer: response });
  }

  /** Every request received, in order (including failed ones). */
  get requests(): readonly HttpRequest[] {
    return this.#requests;
  }

  /** Requests no route matched. */
  get unmatched(): readonly HttpRequest[] {
    return this.#unmatched;
  }

  async request(req: HttpRequest, o?: CallOptions): AsyncResult<HttpResponse> {
    this.#requests.push(req);
    const aborted = abortedErr(o?.signal);
    if (aborted !== undefined) return aborted;
    if (!isHttpUrl(req.url)) {
      return fakeErr('InvalidArgument', 'http.url', 'Not an absolute http(s) URL.', {
        url: req.url,
      });
    }
    let route: Route | undefined;
    for (let i = this.#routes.length - 1; i >= 0; i--) {
      const r = this.#routes[i];
      if (r !== undefined && matches(r.matcher, req)) {
        route = r;
        break;
      }
    }
    if (route === undefined) {
      this.#unmatched.push(req);
      return fakeErr('Io', 'http.noRoute', 'FakeHttpClient: no route for this request.', {
        method: req.method,
        url: req.url,
      });
    }
    const answer = typeof route.answer === 'function' ? route.answer(req) : route.answer;
    if (isError(answer)) return { ok: false, error: toAppError(answer.error, 'http') };
    return this.#respond(req, answer);
  }

  #respond(req: HttpRequest, res: FakeHttpResponse): Result<HttpResponse> {
    const body = toBytes(res.body ?? new Uint8Array(0));
    if (req.maxResponseBytes !== undefined && body.length > req.maxResponseBytes) {
      return fakeErr('Io', 'http.tooLarge', 'The response body exceeds the size limit.', {
        url: req.url,
        maxResponseBytes: req.maxResponseBytes,
      });
    }
    const headers: Record<string, string> = {};
    for (const [k, v] of Object.entries(res.headers ?? {})) headers[k.toLowerCase()] = v;
    return ok({ status: res.status, headers, body, url: res.url ?? req.url });
  }
}

function isHttpUrl(url: string): boolean {
  try {
    const u = new URL(url);
    return u.protocol === 'http:' || u.protocol === 'https:';
  } catch (e: unknown) {
    if (e instanceof TypeError) return false;
    throw e;
  }
}
