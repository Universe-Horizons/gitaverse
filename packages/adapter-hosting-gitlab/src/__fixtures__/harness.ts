/** Builds a GitLab connection over `FakeHttpClient` and routes by method and API path. */
import { AppError, ok, secret, type CallOptions, type Result } from '@git-averse/kernel';
import type { HttpRequest } from '@git-averse/ports';
import {
  FakeClock,
  FakeHttpClient,
  RecordingLogger,
  type FakeHttpResponse,
  type HttpRouteAnswer,
} from '@git-averse/testing';

import type { RetryPolicy } from '../client.js';
import { createGitlabProvider } from '../index.js';
import type { HostedRepoId, HostingProviderPort } from '../provider-types.js';

export const fakeToken = 'glpat-FAKE-token-0000';

export interface Harness {
  readonly provider: HostingProviderPort;
  readonly http: FakeHttpClient;
  readonly clock: FakeClock;
  readonly logger: RecordingLogger;
  /** Routes `METHOD <path below /api/v4>` (exact path, query ignored). */
  route(method: HttpRequest['method'], path: string, answer: HttpRouteAnswer): void;
  /** Requests received, as `METHOD path?query` below the API root. */
  seen(): string[];
}

export interface HarnessOptions {
  readonly token?: string | null;
  readonly host?: string;
  readonly baseUrl?: string;
  readonly retry?: Partial<RetryPolicy>;
  readonly tokenResult?: (o?: CallOptions) => Promise<Result<ReturnType<typeof secret> | null>>;
}

/** A JSON answer. */
export function json(
  status: number,
  body: unknown,
  headers: Record<string, string> = {},
): FakeHttpResponse {
  return {
    status,
    headers: { 'content-type': 'application/json', ...headers },
    body: typeof body === 'string' ? body : JSON.stringify(body),
  };
}

export const repoId: HostedRepoId = { host: 'gitlab.com', owner: 'acme/platform', name: 'app' };
/** Path of `repoId` below the API root. */
export const projectApi = 'projects/acme%2Fplatform%2Fapp';

export function harness(opts: HarnessOptions = {}): Harness {
  const http = new FakeHttpClient();
  const clock = new FakeClock();
  const logger = new RecordingLogger();
  const host = opts.host ?? 'gitlab.com';
  const token = opts.token === undefined ? fakeToken : opts.token;
  const factory = createGitlabProvider({ retry: { baseDelayMs: 100, ...opts.retry } });
  const provider = factory.create({
    http,
    clock,
    logger,
    host,
    ...(opts.baseUrl === undefined ? {} : { baseUrl: opts.baseUrl }),
    token: opts.tokenResult ?? (() => Promise.resolve(ok(token === null ? null : secret(token)))),
  });
  const apiRoot = (u: string): string => {
    const url = new URL(u);
    return `${url.pathname}${url.search}`;
  };
  return {
    provider,
    http,
    clock,
    logger,
    route(method, path, answer) {
      http.route(
        (req) => req.method === method && new URL(req.url).pathname.endsWith(`/api/v4/${path}`),
        answer,
      );
    },
    seen: () =>
      http.requests.map((r) => `${r.method} ${apiRoot(r.url).replace(/^.*?\/api\/v4\//, '')}`),
  };
}

/** A retryable transport failure, as `HttpClientPort` reports network errors. */
export function ioError(): AppError {
  return AppError.create({
    code: 'Io',
    message: { key: 'test.io', fallback: 'connection reset' },
    retryable: true,
  });
}

export function code(r: Result<unknown>): string {
  return r.ok ? 'ok' : r.error.code;
}

export function value<T>(r: Result<T>): T {
  if (!r.ok) throw new Error(`expected Ok, got ${r.error.code}: ${r.error.message.fallback}`);
  return r.value;
}

export function error(r: Result<unknown>): AppError {
  if (r.ok) throw new Error('expected Err, got Ok');
  return r.error;
}

/** Header values of the most recent request. */
export function lastHeaders(h: Harness): Readonly<Record<string, unknown>> {
  return h.http.requests[h.http.requests.length - 1]?.headers ?? {};
}

/** Parsed JSON body of the most recent request. */
export function lastBody(h: Harness): Record<string, unknown> {
  const body = h.http.requests[h.http.requests.length - 1]?.body;
  // Requests built by the adapter carry JSON text.
  return JSON.parse(typeof body === 'string' ? body : '{}') as Record<string, unknown>;
}
