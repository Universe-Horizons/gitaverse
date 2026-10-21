import * as fc from 'fast-check';
import { describe, expect, it } from 'vitest';

import { AppError, err, ok, secret, type AsyncResult, type Secret } from '@git-averse/kernel';
import { FakeHttpClient, RecordingLogger } from '@git-averse/testing';

import { HangingClock, ImmediateClock } from './__fixtures__/harness.js';
import { AzureTransport, authorization, isJwt, type RetryPolicy } from './transport.js';

const retry: RetryPolicy = {
  maxRetries: 3,
  baseDelayMs: 100,
  maxDelayMs: 1000,
  maxRetryAfterMs: 5000,
};
const url = 'https://dev.azure.com/acme/_apis/thing';

function setup(
  opts: {
    token?: string | null;
    tokenError?: boolean;
    clock?: ImmediateClock;
    policy?: RetryPolicy;
  } = {},
) {
  const http = new FakeHttpClient();
  const clock = opts.clock ?? new ImmediateClock();
  const logger = new RecordingLogger();
  const token = opts.token === undefined ? 'fake-pat' : opts.token;
  const transport = new AzureTransport({
    http,
    clock,
    logger,
    retry: opts.policy ?? retry,
    token: (): AsyncResult<Secret | null> =>
      Promise.resolve(
        opts.tokenError === true
          ? err(
              AppError.create({
                code: 'AuthFailed',
                message: { key: 'k', fallback: 'token gone' },
              }),
            )
          : ok(token === null ? null : secret(token)),
      ),
  });
  return { http, clock, logger, transport };
}

const json = (status: number, body: unknown, headers: Record<string, string> = {}) => ({
  status,
  headers,
  body: JSON.stringify(body),
});

describe('authorization', () => {
  it('sends a PAT as Basic with an empty user name', () => {
    expect(authorization('abc')).toBe(`Basic ${btoa(':abc')}`);
  });

  it('sends a JWT as Bearer', () => {
    const jwt = 'eyJhbGciOiJSUzI1NiJ9.eyJzdWIiOiIxIn0.c2ln';
    expect(isJwt(jwt)).toBe(true);
    expect(authorization(jwt)).toBe(`Bearer ${jwt}`);
  });

  it.each(['abc', 'eyJabc', 'eyJa.b', 'a.b.c', '', 'eyJ a.b.c'])('%j is not a JWT', (t) => {
    expect(isJwt(t)).toBe(false);
  });

  it('encodes non-ASCII tokens as UTF-8 (property: decodes back)', () => {
    fc.assert(
      fc.property(
        fc.string({ minLength: 1 }).filter((s) => !isJwt(s)),
        (t) => {
          const header = authorization(t);
          const b64 = header.slice('Basic '.length);
          const bytes = Uint8Array.from(atob(b64), (c) => c.charCodeAt(0));
          expect(new TextDecoder().decode(bytes)).toBe(`:${t}`);
        },
      ),
    );
  });
});

describe('request', () => {
  it('adds api-version and the query, encoding values but keeping $keys', async () => {
    const { http, transport } = setup();
    http.route(() => true, json(200, {}));
    await transport.request({
      method: 'GET',
      url,
      query: { $top: 5, 'a b': 'x&y', skip: undefined, flag: true },
    });
    expect(http.requests[0]?.url).toBe(`${url}?$top=5&a%20b=x%26y&flag=true&api-version=7.1`);
    await transport.request({ method: 'GET', url, apiVersion: '7.1-preview.1' });
    expect(http.requests[1]?.url).toBe(`${url}?api-version=7.1-preview.1`);
  });

  it('sends credentials as a Secret header, JSON bodies with their content type, and never follows redirects itself', async () => {
    const { http, transport } = setup();
    http.route(() => true, json(200, {}));
    await transport.request({
      method: 'POST',
      url,
      json: { a: 1 },
      contentType: 'application/json-patch+json',
    });
    const req = http.requests[0]!;
    expect(req.headers?.['authorization']).toBe(`Basic ${btoa(':fake-pat')}`);
    expect(req.headers?.['content-type']).toBe('application/json-patch+json');
    expect(req.body).toBe('{"a":1}');
    expect(req.followRedirects).toBe(false);
    expect(req.maxResponseBytes).toBeGreaterThan(0);
  });

  it('is anonymous without a token (no Authorization header)', async () => {
    const { http, transport } = setup({ token: null });
    http.route(() => true, json(200, {}));
    expect((await transport.request({ method: 'GET', url })).ok).toBe(true);
    expect(http.requests[0]?.headers).not.toHaveProperty('authorization');
  });

  it('propagates a token failure without sending anything', async () => {
    const { http, transport } = setup({ tokenError: true });
    const r = await transport.request({ method: 'GET', url });
    expect(r.ok ? 'ok' : r.error.code).toBe('AuthFailed');
    expect(http.requests).toHaveLength(0);
  });

  it('exposes text and json of a reply; empty and malformed bodies give undefined', async () => {
    const { http, transport } = setup();
    http.route('https://dev.azure.com/acme/_apis/thing?api-version=7.1', {
      status: 200,
      body: '{"a":1}',
    });
    const r = await transport.request({ method: 'GET', url });
    expect(r.ok && r.value.json()).toEqual({ a: 1 });
    expect(r.ok && r.value.text()).toBe('{"a":1}');
    http.route(() => true, { status: 204 });
    const empty = await transport.request({ method: 'DELETE', url });
    expect(empty.ok && empty.value.json()).toBeUndefined();
    http.route(() => true, { status: 200, body: '{bad' });
    const bad = await transport.request({ method: 'GET', url });
    expect(bad.ok && bad.value.json()).toBeUndefined();
  });

  it('returns acceptStatuses as Ok', async () => {
    const { http, transport } = setup();
    http.route(() => true, json(404, { message: 'nope' }));
    const r = await transport.request({ method: 'GET', url, acceptStatuses: [404] });
    expect(r.ok && r.value.status).toBe(404);
  });

  it('returns an already aborted call as Cancelled without sending', async () => {
    const { http, transport } = setup();
    const ac = new AbortController();
    ac.abort();
    const r = await transport.request({ method: 'GET', url }, { signal: ac.signal });
    expect(r.ok ? 'ok' : r.error.code).toBe('Cancelled');
    expect(http.requests).toHaveLength(0);
  });

  it('keeps a Timeout reason', async () => {
    const { transport } = setup();
    const ac = new AbortController();
    ac.abort(AppError.timeout(50));
    const r = await transport.request({ method: 'GET', url }, { signal: ac.signal });
    expect(r.ok ? 'ok' : r.error.code).toBe('Timeout');
  });
});

describe('error mapping', () => {
  const cases: readonly [number, unknown, string][] = [
    [401, { message: 'TF400813: not authorized' }, 'AuthFailed'],
    [403, { message: 'forbidden' }, 'AuthFailed'],
    [404, { message: 'missing' }, 'NotFound'],
    [410, { message: 'gone' }, 'NotFound'],
    [400, { message: 'bad input' }, 'InvalidArgument'],
    [422, { message: 'bad input' }, 'InvalidArgument'],
    [409, { message: 'conflict' }, 'PreconditionFailed'],
    [412, { message: 'stale' }, 'PreconditionFailed'],
    [418, { message: 'teapot' }, 'Io'],
    [500, { message: 'boom' }, 'Io'],
  ];
  it.each(cases.map(([status, body, code]) => [status, code, body] as const))(
    'maps %i to %s',
    async (status, code, body) => {
      const { http, transport } = setup({ policy: { ...retry, maxRetries: 0 } });
      http.route(() => true, json(status, body));
      const r = await transport.request({ method: 'POST', url });
      expect(r.ok ? 'ok' : r.error.code).toBe(code);
      if (!r.ok) expect(r.error.details['status']).toBe(status);
    },
  );

  it('marks 5xx retryable and 4xx not', async () => {
    const { http, transport } = setup({ policy: { ...retry, maxRetries: 0 } });
    http.route(() => true, json(503, { message: 'down' }));
    const a = await transport.request({ method: 'POST', url });
    expect(!a.ok && a.error.retryable).toBe(true);
    http.route(() => true, json(400, { message: 'x' }));
    const b = await transport.request({ method: 'POST', url });
    expect(!b.ok && b.error.retryable).toBe(false);
  });

  it('classifies not-found exceptions regardless of status and reads the TFS header', async () => {
    const { http, transport } = setup();
    http.route(
      () => true,
      json(400, { message: 'no project', typeKey: 'ProjectDoesNotExistWithNameException' }),
    );
    const a = await transport.request({ method: 'GET', url });
    expect(a.ok ? 'ok' : a.error.code).toBe('NotFound');
    http.route(() => true, {
      status: 403,
      headers: {
        'x-tfs-serviceerror': 'TF401027%3A%20You%20need%20permission',
        'content-type': 'text/plain',
      },
      body: '',
    });
    const b = await transport.request({ method: 'GET', url });
    expect(!b.ok && b.error.message.params?.['message']).toContain('TF401027: You need permission');
  });

  it('clips and de-HTMLs error messages and keeps them redacted', async () => {
    const { http, transport } = setup({ policy: { ...retry, maxRetries: 0 } });
    http.route(() => true, {
      status: 400,
      body: JSON.stringify({ message: `${'x'.repeat(2000)} fake-pat` }),
    });
    const r = await transport.request({ method: 'POST', url });
    expect(!r.ok && (r.error.message.params?.['message'] as string).length).toBeLessThanOrEqual(
      400,
    );
    http.route(() => true, { status: 500, body: '<html><body>Server Error</body></html>' });
    const h = await transport.request({ method: 'POST', url });
    expect(!h.ok && h.error.message.params?.['message']).toBe('HTTP 500');
  });

  it('never leaks the token into errors, logs or headers of errors', async () => {
    const { http, transport, logger } = setup();
    http.route(() => true, json(401, { message: 'token fake-pat rejected' }));
    const r = await transport.request({ method: 'GET', url });
    const text = JSON.stringify(r) + JSON.stringify(logger.records);
    expect(text).not.toContain('fake-pat');
    expect(text).not.toContain(btoa(':fake-pat'));
  });

  it('treats the 203 sign-in page and sign-in redirects as AuthFailed without retrying', async () => {
    const { http, transport } = setup();
    http.route(() => true, {
      status: 203,
      headers: { 'content-type': 'text/html' },
      body: '<html>Sign in</html>',
    });
    const a = await transport.request({ method: 'GET', url });
    expect(a.ok ? 'ok' : a.error.code).toBe('AuthFailed');
    http.route(() => true, {
      status: 302,
      headers: { location: 'https://x.vssps.visualstudio.com/_signin?realm=dev.azure.com' },
    });
    const b = await transport.request({ method: 'GET', url });
    expect(b.ok ? 'ok' : b.error.code).toBe('AuthFailed');
    expect(http.requests).toHaveLength(2);
  });

  it('applies operation-specific mapping first', async () => {
    const { http, transport } = setup();
    http.route(() => true, json(409, { message: 'moved' }));
    const r = await transport.request({
      method: 'PATCH',
      url,
      onError: (f) =>
        AppError.create({
          code: 'PreconditionFailed',
          message: { key: 'x', fallback: f.message },
          details: { reason: 'headChanged' },
        }),
    });
    expect(!r.ok && r.error.details['reason']).toBe('headChanged');
  });

  it('recognises already-exists conflicts', async () => {
    const { http, transport } = setup();
    http.route(() => true, json(409, { message: 'dup', typeKey: 'GitPullRequestExistsException' }));
    const r = await transport.request({ method: 'POST', url });
    expect(!r.ok && r.error.details['reason']).toBe('alreadyExists');
  });
});

describe('retry with backoff', () => {
  it('retries idempotent requests on 503 with exponential delays and succeeds', async () => {
    const { http, transport, clock } = setup();
    let n = 0;
    http.route(
      () => true,
      () => (++n < 4 ? json(503, { message: 'busy' }) : json(200, { done: true })),
    );
    const r = await transport.request({ method: 'GET', url });
    expect(r.ok).toBe(true);
    expect(http.requests).toHaveLength(4);
    expect(clock.delays).toEqual([100, 200, 400]);
  });

  it('caps the backoff delay', async () => {
    const { http, transport, clock } = setup({
      policy: { maxRetries: 5, baseDelayMs: 300, maxDelayMs: 500, maxRetryAfterMs: 1000 },
    });
    http.route(() => true, json(503, { message: 'busy' }));
    await transport.request({ method: 'GET', url });
    expect(clock.delays).toEqual([300, 500, 500, 500, 500]);
  });

  it('gives up after maxRetries and returns the last error', async () => {
    const { http, transport } = setup();
    http.route(() => true, json(502, { message: 'bad gateway' }));
    const r = await transport.request({ method: 'GET', url });
    expect(http.requests).toHaveLength(4);
    expect(!r.ok && r.error.code === 'Io' && r.error.retryable).toBe(true);
  });

  it('retries 500 only for GET', async () => {
    const { http, transport } = setup();
    http.route(() => true, json(500, { message: 'boom' }));
    await transport.request({ method: 'GET', url });
    expect(http.requests).toHaveLength(4);
    await transport.request({ method: 'PUT', url });
    expect(http.requests).toHaveLength(5);
  });

  it('does not repeat POST and PATCH after 5xx unless marked idempotent', async () => {
    const { http, transport } = setup();
    http.route(() => true, json(503, { message: 'busy' }));
    await transport.request({ method: 'POST', url });
    await transport.request({ method: 'PATCH', url });
    expect(http.requests).toHaveLength(2);
    await transport.request({ method: 'POST', url, idempotent: true });
    expect(http.requests).toHaveLength(6);
  });

  it('retries network errors of idempotent requests only', async () => {
    const { http, transport } = setup();
    let n = 0;
    http.route(
      () => true,
      () =>
        ++n < 3
          ? {
              error: AppError.create({
                code: 'Io',
                retryable: true,
                message: { key: 'k', fallback: 'reset' },
              }),
            }
          : json(200, {}),
    );
    expect((await transport.request({ method: 'GET', url })).ok).toBe(true);
    expect(http.requests).toHaveLength(3);
    n = 0;
    const post = await transport.request({ method: 'POST', url });
    expect(post.ok).toBe(false);
    expect(http.requests).toHaveLength(4);
  });

  it('waits for Retry-After on 429, for any method, then succeeds', async () => {
    const { http, transport, clock } = setup();
    let n = 0;
    http.route(
      () => true,
      () => (++n < 2 ? json(429, { message: 'slow down' }, { 'retry-after': '2' }) : json(200, {})),
    );
    expect((await transport.request({ method: 'POST', url })).ok).toBe(true);
    expect(clock.delays).toEqual([2000]);
  });

  it('uses backoff when 429 has no Retry-After', async () => {
    const { http, transport, clock } = setup();
    let n = 0;
    http.route(
      () => true,
      () => (++n < 2 ? json(429, {}) : json(200, {})),
    );
    await transport.request({ method: 'GET', url });
    expect(clock.delays).toEqual([100]);
  });

  it('returns a rate-limit error at once when Retry-After exceeds the cap', async () => {
    const { http, transport, clock } = setup();
    http.route(() => true, json(429, { message: 'slow' }, { 'retry-after': '60' }));
    const r = await transport.request({ method: 'GET', url });
    expect(http.requests).toHaveLength(1);
    expect(clock.delays).toEqual([]);
    expect(
      !r.ok && [
        r.error.code,
        r.error.retryable,
        r.error.details['reason'],
        r.error.details['retryAfterMs'],
      ],
    ).toEqual(['Io', true, 'rateLimited', 60_000]);
  });

  it('reports a rate limit after exhausting retries', async () => {
    const { http, transport } = setup();
    http.route(() => true, json(429, {}, { 'retry-after': '1' }));
    const r = await transport.request({ method: 'GET', url });
    expect(http.requests).toHaveLength(4);
    expect(!r.ok && r.error.details['reason']).toBe('rateLimited');
  });

  it('treats 403 with Retry-After as a rate limit and plain 403 as AuthFailed', async () => {
    const { http, transport } = setup({ policy: { ...retry, maxRetries: 0 } });
    http.route(() => true, json(403, { message: 'throttled' }, { 'retry-after': '3' }));
    const a = await transport.request({ method: 'GET', url });
    expect(!a.ok && a.error.details['reason']).toBe('rateLimited');
    http.route(() => true, json(403, { message: 'denied' }));
    const b = await transport.request({ method: 'GET', url });
    expect(b.ok ? 'ok' : b.error.code).toBe('AuthFailed');
  });

  it('reads X-RateLimit-Delay when Retry-After is absent', async () => {
    const { http, transport } = setup({ policy: { ...retry, maxRetries: 0 } });
    http.route(() => true, json(429, {}, { 'x-ratelimit-delay': '1.5' }));
    const r = await transport.request({ method: 'GET', url });
    expect(!r.ok && r.error.details['retryAfterMs']).toBe(1500);
  });

  it('stops waiting when cancelled during a backoff', async () => {
    const clock = new HangingClock();
    const { http, transport } = setup({ clock });
    http.route(() => true, json(503, { message: 'busy' }));
    const ac = new AbortController();
    const p = transport.request({ method: 'GET', url }, { signal: ac.signal });
    await new Promise((r) => setTimeout(r, 5));
    expect(clock.delays).toEqual([100]);
    ac.abort();
    const r = await p;
    expect(r.ok ? 'ok' : r.error.code).toBe('Cancelled');
    expect(http.requests).toHaveLength(1);
  });

  it('does not retry client errors', async () => {
    const { http, transport } = setup();
    http.route(() => true, json(404, {}));
    await transport.request({ method: 'GET', url });
    expect(http.requests).toHaveLength(1);
  });
});

describe('redirects', () => {
  it('follows same-host redirects with the credential and stops after three hops', async () => {
    const { http, transport } = setup();
    http.route(url + '?api-version=7.1', {
      status: 301,
      headers: { location: '/acme/_apis/other' },
    });
    http.route(/_apis\/other/, { status: 200, body: '{}' });
    const r = await transport.request({ method: 'GET', url });
    expect(r.ok).toBe(true);
    expect(http.requests[1]?.headers?.['authorization']).toBeDefined();
    const loop = setup();
    loop.http.route(() => true, { status: 302, headers: { location: '/again' } });
    const l = await loop.transport.request({ method: 'GET', url });
    expect(l.ok ? 'ok' : l.error.code).toBe('Io');
    expect(loop.http.requests).toHaveLength(4);
  });

  it('refuses redirects to another host so the credential never leaves', async () => {
    const { http, transport } = setup();
    http.route(() => true, {
      status: 302,
      headers: { location: 'https://evil.example.com/steal' },
    });
    const r = await transport.request({ method: 'GET', url });
    expect(r.ok ? 'ok' : r.error.code).toBe('Io');
    expect(http.requests).toHaveLength(1);
  });

  it('returns a redirect without Location as the response (mapped as error)', async () => {
    const { http, transport } = setup();
    http.route(() => true, { status: 302 });
    const r = await transport.request({ method: 'GET', url });
    expect(r.ok).toBe(false);
  });
});
