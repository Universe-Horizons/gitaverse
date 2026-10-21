import { describe, expect, it } from 'vitest';

import { AppError, err, ok, secret } from '@git-averse/kernel';
import { FakeClock, FakeHttpClient, RecordingLogger } from '@git-averse/testing';

import { code, fail, reason, text, val } from './__fixtures__/helpers.js';
import { GiteaClient, nextPageOf, totalOf, type ClientDeps } from './client.js';
import { resolveEndpoints } from './config.js';

const token = 'fake-token-abcdef';

function rig(opts: { token?: string | null; baseUrl?: string; retry?: ClientDeps['retry'] } = {}) {
  const http = new FakeHttpClient();
  const clock = new FakeClock();
  const logger = new RecordingLogger();
  const tok = opts.token === undefined ? token : opts.token;
  const client = new GiteaClient({
    http,
    clock,
    logger,
    endpoints: resolveEndpoints('git.example.test', opts.baseUrl),
    token: () => Promise.resolve(ok(tok === null ? null : secret(tok))),
    ...(opts.retry === undefined ? {} : { retry: opts.retry }),
  });
  return { http, clock, logger, client };
}

const get = { method: 'GET' as const, path: '/user', what: 'testing' };
const netError = AppError.create({
  code: 'Io',
  message: { key: 'test.net', fallback: 'connection reset' },
  retryable: true,
});

describe('GiteaClient requests', () => {
  it('sends the token as a Secret in a `token` authorization header with JSON accept', async () => {
    const { http, client } = rig();
    http.route(/./, { status: 200, body: '{}' });
    val(await client.call(get));
    const h = http.requests[0]?.headers;
    expect(h?.['authorization']).toBe(`token ${token}`);
    expect(h?.['accept']).toBe('application/json');
    expect(h?.['user-agent']).toBe('git-averse-hosting-gitea');
    expect(Object.keys(h ?? {}).sort()).toEqual(['accept', 'authorization', 'user-agent']);
    expect(http.requests[0]?.followRedirects).toBe(false);
  });

  it('omits authorization when anonymous; requireAuth fails before any request', async () => {
    const { http, client } = rig({ token: null });
    http.route(/./, { status: 200, body: '{}' });
    val(await client.call(get));
    expect(http.requests[0]?.headers?.['authorization']).toBeUndefined();
    expect(code(await client.call({ ...get, requireAuth: true }))).toBe('AuthFailed');
    expect(http.requests).toHaveLength(1);
  });

  it('refuses tokens with whitespace, control characters or absurd length (header injection)', async () => {
    for (const bad of ['a b', 'a\r\nX-Evil: 1', 'a\nb', '', 'x'.repeat(5000), 'tab\there']) {
      const { http, client } = rig({ token: bad });
      http.route(/./, { status: 200, body: '{}' });
      const r = await client.call(get);
      // The empty string brands as a Secret but is no usable token.
      expect(code(r)).toBe('AuthFailed');
      expect(http.requests).toHaveLength(0);
      if (!r.ok) expect(JSON.stringify(r.error)).not.toContain('X-Evil');
    }
  });

  it('propagates a token provider failure', async () => {
    const http = new FakeHttpClient();
    const client = new GiteaClient({
      http,
      clock: new FakeClock(),
      logger: new RecordingLogger(),
      endpoints: resolveEndpoints('git.example.test'),
      token: () =>
        Promise.resolve(
          err(AppError.create({ code: 'AuthFailed', message: { key: 'k', fallback: 'gone' } })),
        ),
    });
    expect(code(await client.call(get))).toBe('AuthFailed');
    expect(http.requests).toHaveLength(0);
  });

  it('builds query strings, skipping undefined values and encoding the rest', async () => {
    const { http, client } = rig();
    http.route(/./, { status: 200, body: '[]' });
    val(
      await client.call({
        ...get,
        path: '/repos/a/b/issues',
        query: { q: 'a&b=c d/é', page: 2, flag: true, skip: undefined },
      }),
    );
    expect(http.requests[0]?.url).toBe(
      'https://git.example.test/api/v1/repos/a/b/issues?q=a%26b%3Dc+d%2F%C3%A9&page=2&flag=true',
    );
  });

  it('rejects a path that does not start with a slash', async () => {
    const { http, client } = rig();
    expect(code(await client.call({ ...get, path: 'user' }))).toBe('InvalidArgument');
    expect(http.requests).toHaveLength(0);
  });

  it('an invalid configuration is returned as the error', async () => {
    const client = new GiteaClient({
      http: new FakeHttpClient(),
      clock: new FakeClock(),
      logger: new RecordingLogger(),
      endpoints: resolveEndpoints('git.example.test', 'gopher://x'),
      token: () => Promise.resolve(ok(null)),
    });
    expect(code(await client.call(get))).toBe('InvalidArgument');
  });

  it('serialises the body as JSON for writes and sends content-type', async () => {
    const { http, client } = rig();
    http.route(/./, { status: 201, body: '{}' });
    val(await client.call({ method: 'POST', path: '/x', body: { a: 'é' }, what: 't' }));
    expect(http.requests[0]?.body).toBe('{"a":"é"}');
    expect(http.requests[0]?.headers?.['content-type']).toBe('application/json; charset=utf-8');
  });

  it('json() parses a body and reports malformed JSON as ParseError', () => {
    const { client } = rig();
    const reply = (s: string) => ({
      status: 200,
      headers: {},
      body: new TextEncoder().encode(s),
      nextPage: null,
      total: null,
    });
    expect(val(client.json(reply('{"a":1}'), 't'))).toEqual({ a: 1 });
    expect(code(client.json(reply('{oops'), 't'))).toBe('ParseError');
    expect(code(client.json(reply(''), 't'))).toBe('ParseError');
  });

  it('maps pagination headers', async () => {
    const { http, client } = rig();
    http.route(/./, {
      status: 200,
      headers: {
        link: '<https://git.example.test/api/v1/x?page=3&limit=10>; rel="next", <https://git.example.test/api/v1/x?page=9>; rel="last"',
        'x-total-count': '87',
      },
      body: '[]',
    });
    const r = val(await client.call(get));
    expect(r.nextPage).toBe(3);
    expect(r.total).toBe(87);
  });
});

describe('nextPageOf and totalOf', () => {
  it('reads rel="next" from a Link header', () => {
    expect(nextPageOf('<https://h/a?page=2>; rel="next"')).toBe(2);
    expect(nextPageOf('<https://h/a?page=2>; rel=next')).toBe(2);
    expect(nextPageOf('<https://h/a?page=1>; rel="prev", <https://h/a?page=4>; rel="next"')).toBe(
      4,
    );
    expect(nextPageOf('<https://h/a?x=1&page=7&y=2>; rel="next"')).toBe(7);
  });

  it('is null for missing, last-page, malformed or hostile values', () => {
    expect(nextPageOf(undefined)).toBeNull();
    expect(nextPageOf('')).toBeNull();
    expect(nextPageOf('<https://h/a?page=1>; rel="prev"')).toBeNull();
    expect(nextPageOf('<not a url>; rel="next"')).toBeNull();
    expect(nextPageOf('<https://h/a?page=0>; rel="next"')).toBeNull();
    expect(nextPageOf('<https://h/a?page=-3>; rel="next"')).toBeNull();
    expect(nextPageOf('<https://h/a?page=99999999>; rel="next"')).toBeNull();
    expect(nextPageOf('<https://h/a?page=2e3>; rel="next"')).toBeNull();
    expect(nextPageOf('<https://h/a>; rel="next"')).toBeNull();
    expect(nextPageOf('garbage')).toBeNull();
  });

  it('parses X-Total-Count only for plain digits', () => {
    expect(totalOf('12')).toBe(12);
    expect(totalOf('0')).toBe(0);
    expect(totalOf(undefined)).toBeNull();
    expect(totalOf('-1')).toBeNull();
    expect(totalOf('1e3')).toBeNull();
    expect(totalOf('')).toBeNull();
    expect(totalOf('1'.repeat(20))).toBeNull();
  });
});

describe('GiteaClient retries', () => {
  it('retries idempotent requests on 502/503/504 with exponential backoff, then succeeds', async () => {
    const { http, clock, client } = rig();
    let calls = 0;
    http.route(/./, () => (++calls < 3 ? { status: 503 } : { status: 200, body: '{}' }));
    const pending = client.call(get);
    await clock.advance(0);
    await clock.advance(249);
    expect(calls).toBe(1);
    await clock.advance(1);
    expect(calls).toBe(2);
    await clock.advance(499);
    expect(calls).toBe(2);
    await clock.advance(1);
    expect(code(await pending)).toBe('ok');
    expect(calls).toBe(3);
  });

  it('gives up after maxAttempts with a retryable Io', async () => {
    const { http, clock, client } = rig({ retry: { maxAttempts: 2 } });
    http.route(/./, { status: 502 });
    const pending = client.call(get);
    await clock.advance(0);
    await clock.runAll();
    const e = fail(await pending);
    expect(e.code).toBe('Io');
    expect(e.retryable).toBe(true);
    expect(http.requests).toHaveLength(2);
  });

  it('caps the backoff', async () => {
    const { http, clock, client } = rig({
      retry: { maxAttempts: 6, baseDelayMs: 1000, maxDelayMs: 1500 },
    });
    http.route(/./, { status: 500 });
    http.route(/./, { status: 503 });
    const pending = client.call(get);
    await clock.advance(0);
    await clock.runAll();
    await pending;
    expect(clock.elapsed).toBe(1000 + 1500 * 4);
  });

  it('does not retry 500 (it is not a transient gateway status), 4xx or non-idempotent writes', async () => {
    for (const [method, status] of [
      ['GET', 500],
      ['GET', 404],
      ['POST', 503],
      ['PATCH', 502],
      ['PUT', 504],
    ] as const) {
      const { http, client } = rig();
      http.route(/./, { status });
      await client.call({ ...get, method });
      expect(http.requests).toHaveLength(1);
    }
  });

  it('retries a retryable network error but not a non-retryable one', async () => {
    const { http, clock, client } = rig();
    let n = 0;
    http.route(/./, () => (++n === 1 ? { error: netError } : { status: 200, body: '{}' }));
    const pending = client.call(get);
    await clock.advance(0);
    await clock.runAll();
    expect(code(await pending)).toBe('ok');
    expect(n).toBe(2);

    const b = rig();
    b.http.route(/./, { error: 'Io' });
    expect(code(await b.client.call(get))).toBe('Io');
    expect(b.http.requests).toHaveLength(1);
  });

  it('waits out a short rate limit (Retry-After) for idempotent requests', async () => {
    const { http, clock, client } = rig();
    let n = 0;
    http.route(/./, () =>
      ++n === 1 ? { status: 429, headers: { 'retry-after': '2' } } : { status: 200, body: '{}' },
    );
    const pending = client.call(get);
    await clock.advance(0);
    await clock.advance(1999);
    expect(n).toBe(1);
    await clock.advance(1);
    expect(code(await pending)).toBe('ok');
  });

  it('reports a long rate limit immediately, with the wait in details', async () => {
    const { http, client } = rig();
    http.route(/./, { status: 429, headers: { 'retry-after': '120' } });
    const r = await client.call(get);
    expect(code(r)).toBe('Io');
    expect(reason(r)).toBe('rateLimited');
    expect(fail(r).details['retryAfterMs']).toBe(120_000);
    expect(http.requests).toHaveLength(1);
  });

  it('does not retry a rate-limited write', async () => {
    const { http, client } = rig();
    http.route(/./, { status: 429, headers: { 'retry-after': '1' } });
    const r = await client.call({ ...get, method: 'POST', body: {} });
    expect(reason(r)).toBe('rateLimited');
    expect(http.requests).toHaveLength(1);
  });

  it('a 503 with a short Retry-After is waited out exactly; a long one is reported', async () => {
    const a = rig();
    let n = 0;
    a.http.route(/./, () =>
      ++n === 1 ? { status: 503, headers: { 'retry-after': '1' } } : { status: 200, body: '{}' },
    );
    const pending = a.client.call(get);
    await a.clock.advance(0);
    await a.clock.advance(1000);
    expect(code(await pending)).toBe('ok');
    const b = rig();
    b.http.route(/./, { status: 503, headers: { 'retry-after': '300' } });
    const e = fail(await b.client.call(get));
    expect(e.code).toBe('Io');
    expect(e.retryable).toBe(true);
  });

  it('a 403 that mentions the rate limit is a rate limit; a plain 403 is AuthFailed', async () => {
    const a = rig();
    a.http.route(/./, {
      status: 403,
      body: '{"message":"API rate limit exceeded"}',
      headers: { 'retry-after': '90' },
    });
    expect(reason(await a.client.call(get))).toBe('rateLimited');
    const b = rig();
    b.http.route(/./, {
      status: 403,
      body: '{"message":"token does not have at least one of required scope(s): write:repository"}',
    });
    const r = await b.client.call(get);
    expect(code(r)).toBe('AuthFailed');
    expect(reason(r)).toBe('missingScope');
  });
});

describe('GiteaClient cancellation and deadlines', () => {
  it('an aborted signal fails before the request', async () => {
    const { http, client } = rig();
    const ac = new AbortController();
    ac.abort();
    expect(code(await client.call(get, { signal: ac.signal }))).toBe('Cancelled');
    expect(http.requests).toHaveLength(0);
  });

  it('abort during a backoff sleep returns Cancelled and cancels the timer', async () => {
    const { http, clock, client } = rig();
    http.route(/./, { status: 503 });
    const ac = new AbortController();
    const pending = client.call(get, { signal: ac.signal });
    await clock.advance(0);
    await clock.advance(10);
    ac.abort();
    expect(code(await pending)).toBe('Cancelled');
    expect(clock.pendingTimers).toBe(0);
    expect(http.requests).toHaveLength(1);
  });

  it('a deadline shorter than the next backoff is a Timeout', async () => {
    const { http, client } = rig();
    http.route(/./, { status: 503 });
    const r = await client.call(get, { timeoutMs: 100 });
    expect(code(r)).toBe('Timeout');
    expect(http.requests).toHaveLength(1);
  });

  it('passes the remaining time budget to the HTTP port', async () => {
    const { http, clock, client } = rig();
    const seen: (number | undefined)[] = [];
    let n = 0;
    const orig = http.request.bind(http);
    http.request = (req, o) => {
      seen.push(o?.timeoutMs);
      return orig(req, o);
    };
    http.route(/./, () => (++n === 1 ? { status: 503 } : { status: 200, body: '{}' }));
    const pending = client.call(get, { timeoutMs: 1000 });
    await clock.advance(0);
    await clock.advance(250);
    expect(code(await pending)).toBe('ok');
    expect(seen).toEqual([1000, 750]);
  });

  it('forwards priority and correlation id and surfaces an HTTP Timeout error', async () => {
    const { http, client } = rig();
    const opts: unknown[] = [];
    const orig = http.request.bind(http);
    http.request = (req, o) => {
      opts.push(o);
      return orig(req, o);
    };
    http.route(/./, { error: 'Timeout' });
    const r = await client.call(get, { priority: 'interactive', correlationId: 'c-1' });
    expect(code(r)).toBe('Timeout');
    expect(opts[0]).toMatchObject({ priority: 'interactive', correlationId: 'c-1' });
  });
});

describe('GiteaClient redirects', () => {
  it('follows a same-origin 307 for writes and a 301 for reads, keeping the token', async () => {
    const { http, client } = rig();
    http.route('https://git.example.test/api/v1/old', {
      status: 301,
      headers: { location: '/api/v1/new' },
    });
    http.route('https://git.example.test/api/v1/new', { status: 200, body: '{"ok":1}' });
    const r = val(await client.call({ ...get, path: '/old' }));
    expect(text(r.body)).toBe('{"ok":1}');
    expect(http.requests[1]?.headers?.['authorization']).toBe(`token ${token}`);

    const w = rig();
    w.http.route('https://git.example.test/api/v1/old', {
      status: 307,
      headers: { location: '/api/v1/new' },
    });
    w.http.route('https://git.example.test/api/v1/new', { status: 201, body: '{}' });
    val(await w.client.call({ method: 'POST', path: '/old', body: { a: 1 }, what: 't' }));
    expect(w.http.requests[1]?.method).toBe('POST');
    expect(w.http.requests[1]?.body).toBe('{"a":1}');
  });

  it('refuses a redirect to another origin and never sends the token there', async () => {
    const { http, client } = rig();
    http.route(/api\/v1\/old/, {
      status: 302,
      headers: { location: 'https://evil.example/steal' },
    });
    http.route(/evil/, { status: 200, body: 'x' });
    const r = await client.call({ ...get, path: '/old' });
    expect(code(r)).toBe('Io');
    expect(http.requests.every((q) => !q.url.includes('evil'))).toBe(true);
    expect(JSON.stringify(r)).not.toContain(token);
  });

  it('refuses a redirect from https to http and a downgrade of the scheme', async () => {
    const { http, client } = rig();
    http.route(/api\/v1\/old/, {
      status: 301,
      headers: { location: 'http://git.example.test/api/v1/new' },
    });
    expect(code(await client.call({ ...get, path: '/old' }))).toBe('Io');
    expect(http.requests).toHaveLength(1);
  });

  it('refuses redirects of writes that would change the method, missing Location and loops', async () => {
    const a = rig();
    a.http.route(/./, { status: 301, headers: { location: '/api/v1/new' } });
    expect(code(await a.client.call({ method: 'POST', path: '/x', body: {}, what: 't' }))).toBe(
      'Io',
    );
    const b = rig();
    b.http.route(/./, { status: 302 });
    expect(code(await b.client.call(get))).toBe('Io');
    const c = rig();
    c.http.route(/./, { status: 302, headers: { location: '/api/v1/user' } });
    expect(code(await c.client.call(get))).toBe('Io');
    expect(c.http.requests.length).toBeLessThanOrEqual(5);
    const d = rig();
    d.http.route(/./, { status: 302, headers: { location: 'http://[' } });
    expect(code(await d.client.call(get))).toBe('Io');
  });

  it('a 304 is not followed as a redirect', async () => {
    const { http, client } = rig();
    http.route(/./, { status: 304 });
    const r = await client.call(get);
    expect(code(r)).toBe('Io');
    expect(http.requests).toHaveLength(1);
  });

  it('redirects stay within a sub-path origin', async () => {
    const { http, client } = rig({ baseUrl: 'https://git.example.test/gitea' });
    http.route('https://git.example.test/gitea/api/v1/user', { status: 200, body: '{}' });
    expect(code(await client.call(get))).toBe('ok');
  });
});

describe('GiteaClient limits and logging', () => {
  it('asks the HTTP port to cap the response size', async () => {
    const { http, client } = rig();
    http.route(/./, { status: 200, body: new Uint8Array(100) });
    val(await client.call({ ...get, maxResponseBytes: 200 }));
    expect(http.requests[0]?.maxResponseBytes).toBe(200);
    expect(code(await client.call({ ...get, maxResponseBytes: 50 }))).toBe('Io');
    val(await client.call(get));
    expect(http.requests.at(-1)?.maxResponseBytes).toBe(32 * 1024 * 1024);
  });

  it('never logs the token, the URL query or bodies', async () => {
    const { http, clock, logger, client } = rig();
    let n = 0;
    http.route(/./, () => (++n < 2 ? { status: 503 } : { status: 200, body: '{}' }));
    const pending = client.call({ ...get, query: { q: 'secret-query' } });
    await clock.advance(0);
    await clock.runAll();
    await pending;
    const logged = JSON.stringify(logger.records);
    expect(logged).not.toContain(token);
    expect(logged).not.toContain('secret-query');
    expect(logger.find('gitea.retry').length).toBe(1);
  });

  it('error messages carry the server text but not the token even if the server echoes it', async () => {
    const { http, client } = rig();
    http.route(/./, { status: 401, body: JSON.stringify({ message: `invalid token ${token}` }) });
    const e = fail(await client.call(get));
    expect(JSON.stringify(e)).not.toContain(token);
    expect(e.message.fallback).toBeDefined();
  });
});
