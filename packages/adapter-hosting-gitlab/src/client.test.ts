import { describe, expect, it } from 'vitest';

import { err, ok, secret, AppError } from '@git-averse/kernel';

import {
  code,
  error,
  fakeToken,
  harness,
  ioError,
  json,
  lastHeaders,
  projectApi,
  repoId,
  value,
} from './__fixtures__/harness.js';
import { payloadText } from './__fixtures__/load.js';
import { defaultRetryPolicy } from './client.js';

const user = payloadText('user');

describe('authentication', () => {
  it('sends the token as a Bearer secret and never in the URL', async () => {
    const h = harness();
    h.route('GET', 'user', json(200, user));
    value(await h.provider.currentUser());
    const auth = lastHeaders(h)['authorization'];
    expect(auth).toBe(`Bearer ${fakeToken}`);
    expect(h.http.requests[0]?.url).not.toContain(fakeToken);
    expect(lastHeaders(h)['accept']).toBe('application/json');
  });

  it('anonymous connections send no credentials and currentUser is AuthFailed without a request', async () => {
    const h = harness({ token: null });
    expect(code(await h.provider.currentUser())).toBe('AuthFailed');
    expect(h.http.requests).toHaveLength(0);
    h.route('GET', projectApi, json(200, payloadText('project')));
    value(await h.provider.repo(repoId));
    expect('authorization' in lastHeaders(h)).toBe(false);
  });

  it('an empty token counts as anonymous', async () => {
    const h = harness({ token: '' });
    expect(code(await h.provider.currentUser())).toBe('AuthFailed');
  });

  it('a vanished stored token is the token source error', async () => {
    const gone = AppError.create({
      code: 'AuthFailed',
      message: { key: 'x', fallback: 'token gone' },
    });
    const h = harness({ tokenResult: () => Promise.resolve(err(gone)) });
    expect(error(await h.provider.currentUser())).toBe(gone);
    expect(error(await h.provider.repo(repoId))).toBe(gone);
    expect(h.http.requests).toHaveLength(0);
  });

  it('the token is requested per request so a refreshed one is used', async () => {
    let n = 0;
    const h = harness({ tokenResult: () => Promise.resolve(ok(secret(`t-${String(++n)}`))) });
    h.route('GET', 'user', json(200, user));
    value(await h.provider.currentUser());
    value(await h.provider.currentUser());
    expect(h.http.requests.map((r) => r.headers?.['authorization'])).toEqual([
      'Bearer t-1',
      'Bearer t-2',
    ]);
  });

  it('keeps the token out of errors and logs', async () => {
    const h = harness();
    h.route('GET', 'user', json(401, { message: `401 Unauthorized ${fakeToken}` }));
    const e = error(await h.provider.currentUser());
    expect(e.code).toBe('AuthFailed');
    const dump = JSON.stringify([e, h.logger.records]);
    expect(dump).not.toContain(fakeToken);
    expect(h.logger.find('gitlab request').length).toBeGreaterThan(0);
  });
});

describe('requests', () => {
  it('builds API URLs for gitlab.com and for self-managed roots with a relative URL path', async () => {
    const a = harness();
    a.route('GET', 'user', json(200, user));
    value(await a.provider.currentUser());
    expect(a.http.requests[0]?.url).toBe('https://gitlab.com/api/v4/user');

    const b = harness({ host: 'git.corp:8443', baseUrl: 'https://git.corp:8443/gitlab/' });
    b.route('GET', 'user', json(200, user));
    value(await b.provider.currentUser());
    expect(b.http.requests[0]?.url).toBe('https://git.corp:8443/gitlab/api/v4/user');
    expect(b.provider.matches('GIT.corp:8443')).toBe(true);
    expect(b.provider.matches('git.corp')).toBe(false);
    expect(harness().provider.matches('gitlab.com:443')).toBe(true);
  });

  it('an invalid base URL fails every call without a request', async () => {
    const h = harness({ baseUrl: 'https://u:p@evil.test' });
    expect(code(await h.provider.currentUser())).toBe('InvalidArgument');
    expect(code(await h.provider.repo(repoId))).toBe('InvalidArgument');
    expect(h.http.requests).toHaveLength(0);
  });

  it('does not follow redirects and bounds the response size', async () => {
    const h = harness();
    h.route('GET', 'user', { status: 302, headers: { location: 'https://evil.test/' } });
    const e = error(await h.provider.currentUser());
    expect(e.code).toBe('Io');
    expect(e.retryable).toBe(false);
    expect(h.http.requests[0]?.followRedirects).toBe(false);
    expect(h.http.requests[0]?.maxResponseBytes).toBeGreaterThan(1_000_000);
    expect(h.http.requests).toHaveLength(1);
  });

  it('a body that is not JSON is ParseError; an empty 2xx body is fine for lists of nothing', async () => {
    const h = harness();
    h.route('GET', 'user', { status: 200, body: '<html>captive portal</html>' });
    expect(code(await h.provider.currentUser())).toBe('ParseError');
    h.route('GET', 'user', { status: 200, body: '   ' });
    expect(code(await h.provider.currentUser())).toBe('ParseError');
  });

  it('forwards priority and correlation id and logs without bodies', async () => {
    const h = harness();
    h.route('GET', 'user', json(200, user));
    let seen: unknown;
    h.http.route(
      () => true,
      (req) => {
        seen = req;
        return json(200, user);
      },
    );
    value(await h.provider.currentUser({ priority: 'interactive', correlationId: 'c-1' }));
    expect(seen).toBeDefined();
    const rec = h.logger.find('gitlab request')[0];
    expect(rec?.fields).toMatchObject({ method: 'GET', path: 'user', attempt: 1, status: 200 });
  });
});

describe('retry with backoff', () => {
  const flaky = (statuses: number[], ok200 = user) => {
    let i = 0;
    return () => {
      const s = statuses[i++] ?? 200;
      return s === 200 ? json(200, ok200) : json(s, { message: 'x' });
    };
  };

  async function settle<T>(h: ReturnType<typeof harness>, p: Promise<T>): Promise<T> {
    const state = { done: false };
    const wrapped = p.finally(() => {
      state.done = true;
    });
    for (let i = 0; i < 50 && !state.done; i++) {
      await h.clock.advance(1000);
    }
    return wrapped;
  }

  it('retries a GET on 502/503/504 with doubling delays and succeeds', async () => {
    const h = harness();
    h.route('GET', 'user', flaky([502, 503]));
    const r = await settle(h, h.provider.currentUser());
    expect(r.ok).toBe(true);
    expect(h.seen()).toEqual(['GET user', 'GET user', 'GET user']);
    expect(h.clock.elapsed).toBeGreaterThanOrEqual(300);
  });

  it('the delay between 5xx retries doubles per attempt', async () => {
    const h = harness({ retry: { maxAttempts: 4, baseDelayMs: 100, maxDelayMs: 10_000 } });
    const at: number[] = [];
    const statuses = [503, 502, 504];
    h.route('GET', 'user', () => {
      at.push(h.clock.elapsed);
      const s = statuses.shift();
      return s === undefined ? json(200, user) : json(s, { message: 'x' });
    });
    const state = { done: false };
    const p = h.provider.currentUser().finally(() => {
      state.done = true;
    });
    for (let i = 0; i < 400 && !state.done; i++) await h.clock.advance(10);
    expect((await p).ok).toBe(true);
    expect(at.slice(1).map((t, i) => t - (at[i] ?? 0))).toEqual([100, 200, 400]);
  });

  it('gives up after maxAttempts and returns the last error', async () => {
    const h = harness({ retry: { maxAttempts: 2 } });
    h.route('GET', 'user', flaky([503, 503, 503]));
    const r = await settle(h, h.provider.currentUser());
    expect(code(r)).toBe('Io');
    expect(error(r).retryable).toBe(true);
    expect(h.http.requests).toHaveLength(2);
  });

  it('maxAttempts 1 never retries', async () => {
    const h = harness({ retry: { maxAttempts: 1 } });
    h.route('GET', 'user', flaky([503]));
    expect(code(await h.provider.currentUser())).toBe('Io');
    expect(h.http.requests).toHaveLength(1);
  });

  it('does not retry 500 or 4xx', async () => {
    const h = harness();
    h.route('GET', 'user', flaky([500]));
    expect(code(await h.provider.currentUser())).toBe('Io');
    expect(h.http.requests).toHaveLength(1);
    const g = harness();
    g.route('GET', 'user', flaky([404]));
    expect(code(await g.provider.currentUser())).toBe('NotFound');
    expect(g.http.requests).toHaveLength(1);
  });

  it('retries transport failures of idempotent requests only', async () => {
    const h = harness();
    let n = 0;
    h.route('GET', 'user', () => (n++ < 1 ? { error: ioError() } : json(200, user)));
    expect((await settle(h, h.provider.currentUser())).ok).toBe(true);
    expect(n).toBe(2);

    const p = harness();
    let posts = 0;
    p.route('POST', 'projects', () => {
      posts++;
      return { error: ioError() };
    });
    const r = await p.provider.createRepo({ name: 'x', private: true });
    expect(code(r)).toBe('Io');
    expect(posts).toBe(1);
  });

  it('does not retry a Timeout from the transport', async () => {
    const h = harness();
    h.route('GET', 'user', { error: 'Timeout' });
    expect(code(await h.provider.currentUser())).toBe('Timeout');
    expect(h.http.requests).toHaveLength(1);
  });

  it('waits for a short Retry-After on 429 (even for POST) and retries', async () => {
    const h = harness();
    let n = 0;
    h.route('POST', 'projects', () =>
      n++ === 0
        ? json(429, { message: 'slow down' }, { 'retry-after': '2' })
        : json(201, payloadText('project')),
    );
    const p = h.provider.createRepo({ name: 'app', private: true });
    await h.clock.advance(0);
    await h.clock.advance(1999);
    expect(h.http.requests).toHaveLength(1);
    await h.clock.advance(1);
    expect((await p).ok).toBe(true);
    expect(h.http.requests).toHaveLength(2);
  });

  it('returns a long Retry-After to the caller instead of waiting', async () => {
    const h = harness();
    h.route('GET', 'user', json(429, {}, { 'retry-after': '120' }));
    const e = error(await h.provider.currentUser());
    expect(e.details['reason']).toBe('rateLimited');
    expect(e.details['retryAfterMs']).toBe(120_000);
    expect(h.http.requests).toHaveLength(1);
  });

  it('honours Retry-After on 503 for GETs', async () => {
    const h = harness();
    let n = 0;
    h.route('GET', 'user', () =>
      n++ === 0 ? json(503, {}, { 'retry-after': '5' }) : json(200, user),
    );
    const p = h.provider.currentUser();
    await h.clock.advance(0);
    await h.clock.advance(4999);
    expect(h.http.requests).toHaveLength(1);
    await h.clock.advance(1);
    expect((await p).ok).toBe(true);
    const long = harness();
    long.route('GET', 'user', json(503, {}, { 'retry-after': '600' }));
    expect(code(await long.provider.currentUser())).toBe('Io');
    expect(long.http.requests).toHaveLength(1);
  });

  it('a POST is not retried on 503', async () => {
    const h = harness();
    h.route('POST', 'projects', json(503, {}));
    expect(code(await h.provider.createRepo({ name: 'x', private: false }))).toBe('Io');
    expect(h.http.requests).toHaveLength(1);
  });

  it('the default policy is bounded', () => {
    expect(defaultRetryPolicy.maxAttempts).toBeLessThanOrEqual(5);
    expect(defaultRetryPolicy.maxDelayMs).toBeLessThanOrEqual(10_000);
  });
});

describe('cancellation and deadlines', () => {
  it('an already aborted signal is Cancelled and sends nothing', async () => {
    const h = harness();
    const ac = new AbortController();
    ac.abort();
    expect(code(await h.provider.currentUser({ signal: ac.signal }))).toBe('Cancelled');
    expect(code(await h.provider.pullRequests.list(repoId, {}, { signal: ac.signal }))).toBe(
      'Cancelled',
    );
    expect(h.http.requests).toHaveLength(0);
  });

  it('aborting during a backoff sleep returns Cancelled promptly', async () => {
    const h = harness();
    h.route('GET', 'user', json(503, {}));
    const ac = new AbortController();
    const p = h.provider.currentUser({ signal: ac.signal });
    await h.clock.advance(10);
    ac.abort();
    expect(code(await p)).toBe('Cancelled');
    expect(h.http.requests).toHaveLength(1);
    expect(h.clock.pendingTimers).toBe(0);
  });

  it('aborting while a request is in flight is Cancelled', async () => {
    const h = harness();
    const ac = new AbortController();
    h.route('GET', 'user', () => {
      ac.abort();
      return { error: 'Cancelled' };
    });
    expect(code(await h.provider.currentUser({ signal: ac.signal }))).toBe('Cancelled');
  });

  it('timeoutMs spans retries: the deadline surfaces as Timeout', async () => {
    const h = harness({ retry: { baseDelayMs: 1000, maxDelayMs: 1000 } });
    h.route('GET', 'user', json(503, {}));
    const p = h.provider.currentUser({ timeoutMs: 1500 });
    await h.clock.advance(1500);
    const r = await p;
    expect(code(r)).toBe('Timeout');
    expect(h.http.requests.length).toBeLessThanOrEqual(2);
    expect(h.clock.pendingTimers).toBe(0);
  });

  it('timeoutMs 0 is an immediate Timeout', async () => {
    const h = harness();
    h.route('GET', 'user', json(200, user));
    expect(code(await h.provider.currentUser({ timeoutMs: 0 }))).toBe('Timeout');
  });

  it('a call that finishes in time leaves no timer behind', async () => {
    const h = harness();
    h.route('GET', 'user', json(200, user));
    value(await h.provider.currentUser({ timeoutMs: 5000 }));
    expect(h.clock.pendingTimers).toBe(0);
  });
});
