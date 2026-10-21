import { describe, expect, it } from 'vitest';

import { AppError, err, ok, secret, type Result, type Secret } from '@git-averse/kernel';
import { FakeClock, FakeHttpClient, RecordingLogger } from '@git-averse/testing';

import {
  DcClient,
  conflictReason,
  parseErrorBody,
  parseResetHeader,
  parseRetryAfter,
} from './client.js';
import type { ProviderContext } from './ports.js';

const url = 'https://bb.example.test/ctx';
const tokenText = 'fake-tok-abcdef123456';

function setup(over: Partial<ProviderContext> = {}) {
  const http = new FakeHttpClient();
  const clock = new FakeClock();
  const logger = new RecordingLogger();
  const ctx: ProviderContext = {
    http,
    clock,
    logger,
    host: 'bb.example.test',
    baseUrl: url,
    token: () => Promise.resolve(ok(secret(tokenText))),
    ...over,
  };
  return { http, clock, logger, ctx };
}

const body = (o: unknown): string => JSON.stringify(o);
const apiErr = (message: string, exceptionName?: string, extra: object = {}) =>
  body({ errors: [{ message, exceptionName, ...extra }] });

/** Runs `p` while advancing the fake clock until it settles. */
async function settle<T>(clock: FakeClock, p: Promise<T>): Promise<T> {
  const state = { done: false };
  const wrapped = p.finally(() => {
    state.done = true;
  });
  for (let i = 0; i < 50 && !state.done; i++) {
    await clock.advance(1000);
  }
  return wrapped;
}

const codeOf = (r: Result<unknown>): string => (r.ok ? 'ok' : r.error.code);

describe('DcClient request shape', () => {
  it('sends bearer token, JSON headers, no redirects, size cap and the family URL', async () => {
    const { http, ctx } = setup();
    http.route(/.*/, { status: 200, body: '{"a":1}' });
    const c = new DcClient(ctx);
    const r = await c.json({ method: 'POST', path: '/x', query: { q: 'a b' }, body: { t: 'é' } });
    expect(r).toEqual(ok({ a: 1 }));
    const req = http.requests[0];
    expect(req?.url).toBe(`${url}/rest/api/1.0/x?q=a%20b`);
    expect(req?.method).toBe('POST');
    expect(String(req?.headers?.['authorization'])).toBe(`Bearer ${tokenText}`);
    expect(req?.headers?.['content-type']).toBe('application/json');
    expect(req?.headers?.['x-atlassian-token']).toBe('no-check');
    expect(req?.followRedirects).toBe(false);
    expect(req?.maxResponseBytes).toBeGreaterThan(1024);
    expect(req?.body).toBe('{"t":"é"}');
  });

  it('anonymous requests carry no authorization', async () => {
    const { http, ctx } = setup({ token: () => Promise.resolve(ok(null)) });
    http.route(/.*/, { status: 200, body: '{}' });
    await new DcClient(ctx).json({ method: 'GET', path: '/x' });
    expect(http.requests[0]?.headers?.['authorization']).toBeUndefined();
  });

  it('a token failure is returned and nothing is sent', async () => {
    const { http, ctx } = setup({
      token: () =>
        Promise.resolve(
          err(AppError.create({ code: 'AuthFailed', message: { key: 'k', fallback: 'gone' } })),
        ),
    });
    const r = await new DcClient(ctx).send({ method: 'GET', path: '/x' });
    expect(codeOf(r)).toBe('AuthFailed');
    expect(http.requests).toHaveLength(0);
  });

  it('a bad base URL fails every call with InvalidArgument and sends nothing', async () => {
    const { http, ctx } = setup({ baseUrl: 'ftp://nope' });
    const c = new DcClient(ctx);
    expect(codeOf(await c.send({ method: 'GET', path: '/x' }))).toBe('InvalidArgument');
    expect(codeOf(c.root())).toBe('InvalidArgument');
    expect(http.requests).toHaveLength(0);
  });

  it('an already aborted signal is Cancelled before any request', async () => {
    const { http, ctx } = setup();
    const ac = new AbortController();
    ac.abort();
    expect(
      codeOf(await new DcClient(ctx).send({ method: 'GET', path: '/x' }, { signal: ac.signal })),
    ).toBe('Cancelled');
    expect(http.requests).toHaveLength(0);
  });

  it('empty 2xx body is Ok(undefined); invalid JSON is Io, not retryable', async () => {
    const { http, ctx } = setup();
    http.route({ url: /empty/ }, { status: 204 });
    http.route({ url: /bad/ }, { status: 200, body: '{nope' });
    const c = new DcClient(ctx);
    expect(await c.json({ method: 'GET', path: '/empty' })).toEqual(ok(undefined));
    const r = await c.json({ method: 'GET', path: '/bad' });
    expect(r.ok).toBe(false);
    if (!r.ok) {
      expect(r.error.code).toBe('Io');
      expect(r.error.retryable).toBe(false);
    }
  });

  it('allowStatus returns a non-2xx answer as Ok', async () => {
    const { http, ctx } = setup();
    http.route(/.*/, { status: 404, body: '' });
    const r = await new DcClient(ctx).send({ method: 'GET', path: '/x', allowStatus: [404] });
    expect(r.ok && r.value.status).toBe(404);
  });
});

describe('error mapping', () => {
  const cases: readonly [number, string, string | undefined, Record<string, unknown>?][] = [
    [401, 'AuthFailed', undefined],
    [403, 'AuthFailed', undefined],
    [404, 'NotFound', 'com.atlassian.bitbucket.repository.NoSuchRepositoryException'],
    [400, 'InvalidArgument', undefined],
    [413, 'InvalidArgument', undefined],
    [422, 'InvalidArgument', undefined],
    [
      409,
      'PreconditionFailed',
      'com.atlassian.bitbucket.pull.DuplicatePullRequestException',
      { reason: 'alreadyExists' },
    ],
    [
      409,
      'PreconditionFailed',
      'com.atlassian.bitbucket.pull.PullRequestOutOfDateException',
      { reason: 'headChanged' },
    ],
    [
      409,
      'PreconditionFailed',
      'com.atlassian.bitbucket.pull.PullRequestMergeVetoedException',
      { reason: 'notMergeable' },
    ],
    [409, 'PreconditionFailed', 'something.Else', { reason: 'conflict' }],
    [500, 'Io', undefined],
    [418, 'Io', undefined],
  ];

  it.each(cases)('POST %i is %s', async (status, code, exceptionName, details) => {
    const { http, ctx } = setup();
    http.route(/.*/, { status, body: apiErr('why', exceptionName) });
    const r = await new DcClient(ctx).send({ method: 'POST', path: '/x' });
    expect(r.ok).toBe(false);
    if (r.ok) return;
    expect(r.error.code).toBe(code);
    expect(r.error.details['status']).toBe(status);
    expect(r.error.details['endpoint']).toBe('POST /x');
    for (const [k, v] of Object.entries(details ?? {})) expect(r.error.details[k]).toBe(v);
    expect(r.error.retryable).toBe(status >= 500);
  });

  it('carries vetoes (at most 10, truncated) and the server message', async () => {
    const { http, ctx } = setup();
    const vetoes = Array.from({ length: 15 }, (_v, i) => ({
      summaryMessage: `veto ${i} ${'x'.repeat(500)}`,
    }));
    http.route(/.*/, {
      status: 409,
      body: apiErr('Merge vetoed', 'x.PullRequestMergeVetoedException', { vetoes }),
    });
    const r = await new DcClient(ctx).send({ method: 'POST', path: '/m' });
    if (r.ok) throw new Error('expected error');
    const v = r.error.details['vetoes'] as string[];
    expect(v).toHaveLength(10);
    expect(v[0]?.length).toBeLessThanOrEqual(201);
    expect(r.error.message.fallback).toContain('Merge vetoed');
  });

  it('a plain-text or HTML error body becomes a truncated message', async () => {
    const { http, ctx } = setup();
    http.route(/.*/, { status: 400, body: `<html>${'z'.repeat(5000)}</html>` });
    const r = await new DcClient(ctx).send({ method: 'GET', path: '/x' });
    if (r.ok) throw new Error('expected error');
    expect(r.error.message.fallback.length).toBeLessThan(400);
  });

  it('redirect to a login page is AuthFailed, other redirects are Io naming the base URL', async () => {
    const { http, ctx } = setup();
    http.route(
      { url: /login/ },
      { status: 302, headers: { location: 'https://bb.example.test/ctx/login?next=/' } },
    );
    http.route({ url: /moved/ }, { status: 301, headers: { location: 'https://elsewhere.test/' } });
    const c = new DcClient(ctx);
    expect(codeOf(await c.send({ method: 'GET', path: '/login' }))).toBe('AuthFailed');
    const r = await c.send({ method: 'GET', path: '/moved' });
    expect(codeOf(r)).toBe('Io');
    // the redirect target is never followed
    expect(http.requests.every((q) => !q.url.includes('elsewhere'))).toBe(true);
  });

  it('never leaks the token through errors, even if the server echoes it', async () => {
    const { http, ctx } = setup();
    http.route(/.*/, { status: 400, body: apiErr(`bad header Bearer ${tokenText}`) });
    const r = await new DcClient(ctx).send({ method: 'GET', path: '/x' });
    if (r.ok) throw new Error('expected error');
    expect(JSON.stringify(r.error)).not.toContain(tokenText);
  });

  it('never logs the token', async () => {
    const { http, ctx, logger } = setup();
    http.route(/.*/, { status: 200, body: '{}' });
    await new DcClient(ctx).json({ method: 'GET', path: '/x' });
    expect(JSON.stringify(logger.records)).not.toContain(tokenText);
  });
});

describe('retry with backoff', () => {
  it('retries GET on 503 with doubling delays then succeeds', async () => {
    const { http, ctx, clock } = setup();
    let n = 0;
    http.route(/.*/, () =>
      ++n < 3 ? { status: 503, body: '' } : { status: 200, body: '{"ok":true}' },
    );
    const c = new DcClient(ctx, { baseDelayMs: 250 });
    const p = c.json({ method: 'GET', path: '/x' });
    await clock.advance(0);
    expect(http.requests).toHaveLength(1);
    await clock.advance(249);
    expect(http.requests).toHaveLength(1);
    await clock.advance(1);
    expect(http.requests).toHaveLength(2);
    await clock.advance(499);
    expect(http.requests).toHaveLength(2);
    await clock.advance(1);
    expect(await p).toEqual(ok({ ok: true }));
    expect(http.requests).toHaveLength(3);
  });

  it('gives up after maxAttempts and returns the last error', async () => {
    const { http, ctx, clock } = setup();
    http.route(/.*/, { status: 502, body: '' });
    const r = await settle(
      clock,
      new DcClient(ctx, { maxAttempts: 4 }).send({ method: 'GET', path: '/x' }),
    );
    expect(http.requests).toHaveLength(4);
    expect(codeOf(r)).toBe('Io');
  });

  it('retries retryable network errors for GET but not for POST', async () => {
    const { http, ctx, clock } = setup();
    http.route(/.*/, {
      error: AppError.create({
        code: 'Io',
        message: { key: 'k', fallback: 'down' },
        retryable: true,
      }),
    });
    const get = await settle(clock, new DcClient(ctx).send({ method: 'GET', path: '/x' }));
    expect(codeOf(get)).toBe('Io');
    expect(http.requests).toHaveLength(3);
    const before = http.requests.length;
    const post = await new DcClient(ctx).send({ method: 'POST', path: '/x' });
    expect(codeOf(post)).toBe('Io');
    expect(http.requests.length).toBe(before + 1);
  });

  it('does not retry 500 (not transient) or client errors', async () => {
    const { http, ctx } = setup();
    http.route({ url: /five/ }, { status: 500 });
    http.route({ url: /four/ }, { status: 400 });
    const c = new DcClient(ctx);
    await c.send({ method: 'GET', path: '/five' });
    await c.send({ method: 'GET', path: '/four' });
    expect(http.requests).toHaveLength(2);
  });

  it('honours a short Retry-After on 429 (also for POST) and waits exactly that long', async () => {
    const { http, ctx, clock } = setup();
    let n = 0;
    http.route(/.*/, () =>
      ++n === 1 ? { status: 429, headers: { 'retry-after': '2' } } : { status: 200, body: '{}' },
    );
    const p = new DcClient(ctx).json({ method: 'POST', path: '/x' });
    await clock.advance(0);
    await clock.advance(1999);
    expect(http.requests).toHaveLength(1);
    await clock.advance(1);
    expect(await p).toEqual(ok({}));
  });

  it('a long Retry-After is returned at once as retryable rateLimited with retryAfterMs', async () => {
    const { http, ctx, clock } = setup();
    http.route(/.*/, { status: 429, headers: { 'retry-after': '120' } });
    const r = await new DcClient(ctx).send({ method: 'GET', path: '/x' });
    if (r.ok) throw new Error('expected error');
    expect(r.error.code).toBe('Io');
    expect(r.error.retryable).toBe(true);
    expect(r.error.details['reason']).toBe('rateLimited');
    expect(r.error.details['retryAfterMs']).toBe(120_000);
    expect(http.requests).toHaveLength(1);
    expect(clock.pendingTimers).toBe(0);
  });

  it('a 429 without hints uses the default window', async () => {
    const { http, ctx } = setup();
    http.route(/.*/, { status: 429 });
    const r = await new DcClient(ctx, { defaultRateLimitMs: 45_000 }).send({
      method: 'GET',
      path: '/x',
    });
    if (r.ok) throw new Error('expected error');
    expect(r.error.details['retryAfterMs']).toBe(45_000);
  });

  it('uses the reset header when there is no Retry-After', async () => {
    const { http, ctx, clock } = setup();
    http.route(/.*/, {
      status: 429,
      headers: { 'x-ratelimit-reset': String(Math.floor(clock.now() / 1000) + 90) },
    });
    const r = await new DcClient(ctx).send({ method: 'GET', path: '/x' });
    if (r.ok) throw new Error('expected error');
    expect(r.error.details['retryAfterMs']).toBeGreaterThan(80_000);
  });

  it('cancelling during the backoff wait returns Cancelled and clears the timer', async () => {
    const { http, ctx, clock } = setup();
    http.route(/.*/, { status: 503 });
    const ac = new AbortController();
    const p = new DcClient(ctx).send({ method: 'GET', path: '/x' }, { signal: ac.signal });
    await clock.advance(0);
    expect(clock.pendingTimers).toBe(1);
    ac.abort();
    expect(codeOf(await p)).toBe('Cancelled');
    expect(clock.pendingTimers).toBe(0);
    expect(http.requests).toHaveLength(1);
  });

  it('503 with Retry-After uses it', async () => {
    const { http, ctx, clock } = setup();
    let n = 0;
    http.route(/.*/, () =>
      ++n === 1 ? { status: 503, headers: { 'retry-after': '3' } } : { status: 200, body: '{}' },
    );
    const p = new DcClient(ctx).json({ method: 'GET', path: '/x' });
    await clock.advance(0);
    await clock.advance(2999);
    expect(http.requests).toHaveLength(1);
    await clock.advance(1);
    expect(await p).toEqual(ok({}));
  });

  it('fetches a fresh token for each attempt', async () => {
    let calls = 0;
    const { http, ctx, clock } = setup({
      token: (): Promise<Result<Secret | null>> =>
        Promise.resolve(ok(secret(`fake-token-${++calls}`))),
    });
    let n = 0;
    http.route(/.*/, () => (++n === 1 ? { status: 503 } : { status: 200, body: '{}' }));
    const p = new DcClient(ctx).json({ method: 'GET', path: '/x' });
    await clock.advance(0);
    await clock.advance(1000);
    await p;
    expect(http.requests.map((r) => String(r.headers?.['authorization']))).toEqual([
      'Bearer fake-token-1',
      'Bearer fake-token-2',
    ]);
  });
});

describe('header parsing', () => {
  it('parseRetryAfter reads seconds and dates', () => {
    expect(parseRetryAfter('5', 0)).toBe(5000);
    expect(parseRetryAfter(' 0 ', 0)).toBe(0);
    expect(parseRetryAfter(new Date(10_000).toUTCString(), 4000)).toBe(6000);
    expect(parseRetryAfter(new Date(1000).toUTCString(), 9000)).toBe(0);
    expect(parseRetryAfter('soon', 0)).toBeUndefined();
    expect(parseRetryAfter('-5', 0)).toBeUndefined();
    expect(parseRetryAfter(undefined, 0)).toBeUndefined();
  });

  it('parseResetHeader accepts seconds and milliseconds', () => {
    expect(parseResetHeader('100', 40_000)).toBe(60_000);
    expect(parseResetHeader('1700000100000', 1_700_000_000_000)).toBe(100_000);
    expect(parseResetHeader('x', 0)).toBeUndefined();
    expect(parseResetHeader(undefined, 0)).toBeUndefined();
  });

  it('parseErrorBody copes with garbage', () => {
    expect(parseErrorBody(new Uint8Array())).toEqual({ vetoes: [] });
    expect(parseErrorBody(new TextEncoder().encode('{"errors":[]}'))).toEqual({ vetoes: [] });
    expect(parseErrorBody(new TextEncoder().encode('{"errors":"x"}'))).toEqual({ vetoes: [] });
    expect(parseErrorBody(new TextEncoder().encode('[1]'))).toEqual({ vetoes: [] });
    expect(parseErrorBody(new Uint8Array(2_000_000))).toEqual({ vetoes: [] });
    expect(parseErrorBody(new TextEncoder().encode('plain text')).message).toBe('plain text');
  });

  it('conflictReason classifies exception names', () => {
    expect(conflictReason(undefined)).toBe('conflict');
    expect(conflictReason('a.DraftPullRequestException')).toBe('draft');
    expect(conflictReason('a.RepositoryNameExistsException')).toBe('alreadyExists');
    expect(conflictReason('a.PullRequestStateException')).toBe('notMergeable');
  });
});
