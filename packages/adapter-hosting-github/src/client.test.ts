import { describe, expect, it } from 'vitest';

import { AppError, err, ok, secret, type Secret } from '@git-averse/kernel';
import { FakeClock, RecordingLogger } from '@git-averse/testing';

import { ScriptedHttp, json, type Step } from './__fixtures__/scripted-http.js';
import { GithubClient, nextPageOf, type ApiRequest } from './client.js';
import { resolveEndpoints } from './config.js';

const TOKEN = 'ghp_FAKEclienttoken0000000000000000001';

function make(
  steps: Step[],
  opts: { token?: string | null; fallback?: Step; base?: string; host?: string } = {},
) {
  const http = new ScriptedHttp(steps, opts.fallback);
  const clock = new FakeClock();
  const logger = new RecordingLogger();
  const token = opts.token === undefined ? TOKEN : opts.token;
  const client = new GithubClient({
    http,
    clock,
    logger,
    endpoints: resolveEndpoints(opts.host ?? 'github.com', opts.base),
    token: async () => ok(token === null ? null : secret(token)),
  });
  return { http, clock, logger, client };
}

const get = (path = '/x', extra: Partial<ApiRequest> = {}): ApiRequest => ({
  method: 'GET',
  path,
  what: 'testing',
  ...extra,
});
const code = (r: { ok: boolean; error?: AppError }): string =>
  r.ok ? 'ok' : (r.error?.code ?? '?');

describe('request construction', () => {
  it('sends versioned JSON headers and the token as a Secret Bearer header', async () => {
    const { http, client } = make([json(200, {})]);
    expect((await client.call(get('/user'))).ok).toBe(true);
    const req = http.requests[0];
    expect(req?.url).toBe('https://api.github.com/user');
    expect(req?.headers?.['accept']).toBe('application/vnd.github+json');
    expect(req?.headers?.['x-github-api-version']).toBe('2022-11-28');
    expect(req?.headers?.['user-agent']).toMatch(/git-averse/);
    expect(req?.headers?.['authorization']).toBe(`Bearer ${TOKEN}`);
    expect(req?.body).toBeUndefined();
    expect(req?.followRedirects).toBe(false);
    expect(req?.maxResponseBytes).toBeGreaterThan(1_000_000);
  });

  it('POST sends a JSON body with a content type; GET never sends one', async () => {
    const { http, client } = make([json(201, {}), json(200, {})]);
    await client.call({ method: 'POST', path: '/x', what: 't', body: { a: 'é\u{1F680}' } });
    await client.call({ method: 'GET', path: '/x', what: 't', body: { ignored: true } });
    expect(http.requests[0]?.body).toBe('{"a":"é\u{1F680}"}');
    expect(http.requests[0]?.headers?.['content-type']).toMatch(/application\/json/);
    expect(http.requests[1]?.body).toBeUndefined();
  });

  it('encodes query parameters and skips undefined ones', async () => {
    const { http, client } = make([json(200, [])]);
    await client.call(get('/s', { query: { q: 'a b&c=d', n: 3, f: false, skip: undefined } }));
    expect(http.requests[0]?.url).toBe('https://api.github.com/s?q=a+b%26c%3Dd&n=3&f=false');
  });

  it('anonymous requests carry no authorization header', async () => {
    const { http, client } = make([json(200, {})], { token: null });
    await client.call(get());
    expect(http.requests[0]?.headers).not.toHaveProperty('authorization');
  });

  it('requireAuth without a token fails before the network', async () => {
    const { http, client } = make([], { token: null });
    const r = await client.call(get('/user', { requireAuth: true }));
    expect(code(r)).toBe('AuthFailed');
    expect(http.requests).toHaveLength(0);
  });

  it.each(['abc\ndef', 'abc def', 'a\u0000b', 'a\u2028b', 'gh\u00e9token', '', 'x'.repeat(5000)])(
    'refuses malformed token %j without echoing it',
    async (token) => {
      const { http, client } = make([], { token });
      const r = await client.call(get());
      expect(code(r)).toBe('AuthFailed');
      expect(http.requests).toHaveLength(0);
      if (token.length > 0 && token.length < 100) expect(JSON.stringify(r)).not.toContain(token);
    },
  );

  it('propagates a token source failure', async () => {
    const http = new ScriptedHttp([]);
    const client = new GithubClient({
      http,
      clock: new FakeClock(),
      logger: new RecordingLogger(),
      endpoints: resolveEndpoints('github.com'),
      token: async () =>
        err(AppError.create({ code: 'AuthFailed', message: { key: 'k', fallback: 'gone' } })),
    });
    expect(code(await client.call(get()))).toBe('AuthFailed');
    expect(http.requests).toHaveLength(0);
  });

  it('calls the token source per request so refreshed tokens are used', async () => {
    const http = new ScriptedHttp([], json(200, {}));
    let n = 0;
    const client = new GithubClient({
      http,
      clock: new FakeClock(),
      logger: new RecordingLogger(),
      endpoints: resolveEndpoints('github.com'),
      token: async (): Promise<ReturnType<typeof ok<Secret | null>>> =>
        ok(secret(`ghp_FAKErefresh${n++}aaaaaaaaaaaaaaaa`)),
    });
    await client.call(get());
    await client.call(get());
    expect(http.requests[0]?.headers?.['authorization']).not.toBe(
      http.requests[1]?.headers?.['authorization'],
    );
  });

  it('an invalid configuration fails every call as InvalidArgument without network', async () => {
    const { http, client } = make([], { base: 'ftp://nope' });
    expect(code(await client.call(get()))).toBe('InvalidArgument');
    expect(client.graphqlUrl().ok).toBe(false);
    expect(http.requests).toHaveLength(0);
  });

  it('refuses a url outside the API origin and malformed paths', async () => {
    const { http, client } = make([]);
    expect(
      code(await client.call({ method: 'POST', url: 'https://evil.example/graphql', what: 't' })),
    ).toBe('InvalidArgument');
    expect(
      code(
        await client.call({
          method: 'POST',
          url: 'https://api.github.com.evil.example/x',
          what: 't',
        }),
      ),
    ).toBe('InvalidArgument');
    expect(code(await client.call({ method: 'GET', path: 'no-slash', what: 't' }))).toBe(
      'InvalidArgument',
    );
    expect(code(await client.call({ method: 'GET', what: 't' }))).toBe('InvalidArgument');
    expect(http.requests).toHaveLength(0);
  });

  it('a pre-aborted signal is Cancelled and a timeout signal Timeout, without network', async () => {
    const { http, client } = make([]);
    const ac = new AbortController();
    ac.abort();
    expect(code(await client.call(get(), { signal: ac.signal }))).toBe('Cancelled');
    const t = new AbortController();
    t.abort(AppError.timeout(5));
    expect(code(await client.call(get(), { signal: t.signal }))).toBe('Timeout');
    expect(http.requests).toHaveLength(0);
  });

  it('forwards signal, priority and correlation id to the HTTP port', async () => {
    const { http, client } = make([json(200, {})]);
    const ac = new AbortController();
    await client.call(get(), { signal: ac.signal, priority: 'visible', correlationId: 'c1' });
    expect(http.options[0]).toMatchObject({
      signal: ac.signal,
      priority: 'visible',
      correlationId: 'c1',
    });
  });
});

describe('responses', () => {
  it('2xx is Ok with headers and page number; json parses', async () => {
    const { client } = make([
      json(200, [1, 2], {
        link: '<https://api.github.com/x?page=3>; rel="next", <https://api.github.com/x?page=9>; rel="last"',
      }),
    ]);
    const r = await client.call(get());
    expect(r.ok && r.value.nextPage).toBe(3);
    if (r.ok) expect(client.json(r.value, 't')).toEqual({ ok: true, value: [1, 2] });
  });

  it('malformed JSON is a ParseError', async () => {
    const { client } = make([{ status: 200, body: '<html>' }]);
    const r = await client.call(get());
    expect(r.ok).toBe(true);
    if (r.ok) expect(code(client.json(r.value, 't'))).toBe('ParseError');
  });

  it('non-2xx maps through the default mapper; mapError takes precedence and may fall through', async () => {
    const a = make([json(404, { message: 'Not Found' })]);
    expect(code(await a.client.call(get()))).toBe('NotFound');
    const custom = AppError.create({
      code: 'PreconditionFailed',
      message: { key: 'k', fallback: 'f' },
    });
    const b = make([json(404, {})]);
    expect(code(await b.client.call(get('/x', { mapError: () => custom })))).toBe(
      'PreconditionFailed',
    );
    const c = make([json(404, {})]);
    expect(code(await c.client.call(get('/x', { mapError: () => undefined })))).toBe('NotFound');
  });

  it('error messages and logs never contain the token even when the server reflects it', async () => {
    const { client, logger } = make([json(401, { message: `Bad credentials: ${TOKEN}` })]);
    const r = await client.call(get());
    expect(JSON.stringify(r)).not.toContain(TOKEN);
    expect(JSON.stringify(logger.records)).not.toContain(TOKEN);
  });
});

describe('retry with backoff', () => {
  it('retries a GET on 502 after 250 ms then 500 ms and succeeds', async () => {
    const { http, clock, client } = make([json(502, {}), json(503, {}), json(200, { ok: 1 })]);
    const p = client.call(get());
    await clock.advance(0);
    expect(http.requests).toHaveLength(1);
    await clock.advance(249);
    expect(http.requests).toHaveLength(1);
    await clock.advance(1);
    expect(http.requests).toHaveLength(2);
    await clock.advance(499);
    expect(http.requests).toHaveLength(2);
    await clock.advance(1);
    expect((await p).ok).toBe(true);
    expect(http.requests).toHaveLength(3);
  });

  it('gives up after maxAttempts and returns the last server error', async () => {
    const { http, clock, client } = make([], { fallback: json(503, {}) });
    const p = client.call(get());
    await clock.runAll();
    const r = await p;
    expect(code(r)).toBe('Io');
    expect(!r.ok && r.error.retryable).toBe(true);
    expect(http.requests).toHaveLength(3);
  });

  it('retries network failures of idempotent requests', async () => {
    const { http, clock, client } = make([{ error: 'Io' }, json(200, {})]);
    const p = client.call(get());
    await clock.runAll();
    expect((await p).ok).toBe(true);
    expect(http.requests).toHaveLength(2);
  });

  it('never retries non-idempotent requests on 5xx or network errors', async () => {
    const a = make([json(502, {})]);
    expect(code(await a.client.call({ method: 'POST', path: '/x', what: 't', body: {} }))).toBe(
      'Io',
    );
    expect(a.http.requests).toHaveLength(1);
    const b = make([{ error: 'Io' }]);
    expect(code(await b.client.call({ method: 'PUT', path: '/x', what: 't' }))).toBe('Io');
    expect(b.http.requests).toHaveLength(1);
  });

  it('an idempotent POST (GraphQL) is retried when flagged', async () => {
    const { http, clock, client } = make([json(502, {}), json(200, {})]);
    const p = client.call({ method: 'POST', path: '/x', what: 't', idempotent: true, body: {} });
    await clock.runAll();
    expect((await p).ok).toBe(true);
    expect(http.requests).toHaveLength(2);
  });

  it('does not retry 4xx, timeouts or cancellations', async () => {
    for (const step of [
      json(400, {}),
      json(404, {}),
      { error: 'Timeout' } as Step,
      { error: 'Cancelled' } as Step,
    ]) {
      const { http, client } = make([step]);
      expect((await client.call(get())).ok).toBe(false);
      expect(http.requests).toHaveLength(1);
    }
  });

  it('waits out a short rate limit (Retry-After 1 s) for GET', async () => {
    const { http, clock, client } = make([json(429, {}, { 'retry-after': '1' }), json(200, {})]);
    const p = client.call(get());
    await clock.advance(0);
    await clock.advance(999);
    expect(http.requests).toHaveLength(1);
    await clock.advance(1);
    expect((await p).ok).toBe(true);
  });

  it('reports a long rate limit immediately with retryAfterMs and no sleeping', async () => {
    const { http, clock, client } = make([
      json(
        403,
        { message: 'API rate limit exceeded' },
        { 'x-ratelimit-remaining': '0', 'retry-after': '30' },
      ),
    ]);
    const r = await client.call(get());
    expect(r.ok).toBe(false);
    if (!r.ok) {
      expect(r.error.details['reason']).toBe('rateLimited');
      expect(r.error.details['retryAfterMs']).toBe(30_000);
    }
    expect(http.requests).toHaveLength(1);
    expect(clock.pendingTimers).toBe(0);
  });

  it('a rate-limited write is reported, never repeated', async () => {
    const { http, client } = make([json(429, {}, { 'retry-after': '1' })]);
    const r = await client.call({ method: 'POST', path: '/x', what: 't', body: {} });
    expect(code(r)).toBe('Io');
    expect(http.requests).toHaveLength(1);
  });

  it('503 with a long Retry-After is not waited for', async () => {
    const { http, client } = make([json(503, {}, { 'retry-after': '120' })]);
    expect(code(await client.call(get()))).toBe('Io');
    expect(http.requests).toHaveLength(1);
  });

  it('503 with a short Retry-After waits that long instead of the backoff', async () => {
    const { http, clock, client } = make([json(503, {}, { 'retry-after': '1' }), json(200, {})]);
    const p = client.call(get());
    await clock.advance(0);
    await clock.advance(500);
    expect(http.requests).toHaveLength(1);
    await clock.advance(500);
    expect((await p).ok).toBe(true);
  });

  it('cancelling during a backoff wait ends the call with Cancelled and clears the timer', async () => {
    const { http, clock, client } = make([json(502, {})], { fallback: json(200, {}) });
    const ac = new AbortController();
    const p = client.call(get(), { signal: ac.signal });
    await clock.advance(10);
    ac.abort();
    expect(code(await p)).toBe('Cancelled');
    expect(clock.pendingTimers).toBe(0);
    expect(http.requests).toHaveLength(1);
  });

  it('a deadline shorter than the next backoff gives Timeout instead of sleeping', async () => {
    const { http, clock, client } = make([json(502, {})]);
    const r = await client.call(get(), { timeoutMs: 100 });
    expect(code(r)).toBe('Timeout');
    expect(http.requests).toHaveLength(1);
    expect(clock.pendingTimers).toBe(0);
  });

  it('passes the remaining time to later attempts', async () => {
    const { http, clock, client } = make([json(502, {}), json(200, {})]);
    const p = client.call(get(), { timeoutMs: 1000 });
    await clock.advance(0);
    await clock.advance(250);
    await p;
    expect(http.options[0]?.timeoutMs).toBe(1000);
    expect(http.options[1]?.timeoutMs).toBe(750);
  });

  it('a spent deadline between attempts is a Timeout', async () => {
    const { http, clock, client } = make([{ error: 'Io' }, { error: 'Io' }]);
    const first = client.call(get(), { timeoutMs: 400 });
    await clock.advance(0);
    await clock.advance(250);
    expect(code(await first)).toBe('Timeout');
    expect(http.requests).toHaveLength(2);
  });
});

describe('redirects', () => {
  const move = (status: number, location: string): Step => ({ status, headers: { location } });

  it('follows a same-origin 301 for GET (renamed repository)', async () => {
    const { http, client } = make([
      move(301, 'https://api.github.com/repositories/42/pulls'),
      json(200, []),
    ]);
    expect((await client.call(get('/repos/a/b/pulls'))).ok).toBe(true);
    expect(http.requests[1]?.url).toBe('https://api.github.com/repositories/42/pulls');
    expect(http.requests[1]?.headers?.['authorization']).toBe(`Bearer ${TOKEN}`);
  });

  it('follows relative Locations and keeps the method and body on 307/308', async () => {
    const { http, client } = make([move(307, '/repositories/42/issues'), json(201, {})]);
    await client.call({ method: 'POST', path: '/repos/a/b/issues', what: 't', body: { t: 1 } });
    expect(http.requests[1]?.url).toBe('https://api.github.com/repositories/42/issues');
    expect(http.requests[1]?.method).toBe('POST');
    expect(http.requests[1]?.body).toBe('{"t":1}');
  });

  it('refuses a redirect to another origin and never sends the token there', async () => {
    const { http, client } = make([move(302, 'https://evil.example/steal')], {
      fallback: json(200, {}),
    });
    const r = await client.call(get());
    expect(code(r)).toBe('Io');
    expect(http.requests).toHaveLength(1);
    expect(JSON.stringify(http.requests.slice(1))).not.toContain(TOKEN);
  });

  it('refuses a downgrade to http and a lookalike host', async () => {
    for (const to of [
      'http://api.github.com/x',
      'https://api.github.com.evil.example/x',
      'https://api.github.com:444/x',
    ]) {
      const { http, client } = make([move(301, to)]);
      expect(code(await client.call(get()))).toBe('Io');
      expect(http.requests).toHaveLength(1);
    }
  });

  it('refuses redirects without a Location, loops, and method-changing redirects of writes', async () => {
    expect(code(await make([{ status: 302 }]).client.call(get()))).toBe('Io');
    const loop = make([], { fallback: move(301, '/again') });
    expect(code(await loop.client.call(get()))).toBe('Io');
    expect(loop.http.requests.length).toBeLessThanOrEqual(5);
    const w = make([move(301, '/other')]);
    expect(code(await w.client.call({ method: 'POST', path: '/x', what: 't', body: {} }))).toBe(
      'Io',
    );
    expect(w.http.requests).toHaveLength(1);
    expect(code(await make([move(301, 'http://[bad')]).client.call(get()))).toBe('Io');
  });

  it('a redirect does not consume a retry attempt', async () => {
    const { http, clock, client } = make([
      json(502, {}),
      move(301, '/r'),
      json(502, {}),
      json(200, {}),
    ]);
    const p = client.call(get());
    await clock.runAll();
    expect((await p).ok).toBe(true);
    expect(http.requests).toHaveLength(4);
  });
});

describe('GHES base URLs', () => {
  it('uses the instance REST base and its own origin for redirects', async () => {
    const { http, client } = make([move301(), json(200, {})], { host: 'ghe.example.com' });
    expect((await client.call(get('/user'))).ok).toBe(true);
    expect(http.requests[0]?.url).toBe('https://ghe.example.com/api/v3/user');
    expect(http.requests[1]?.url).toBe('https://ghe.example.com/api/v3/user2');
    function move301(): Step {
      return { status: 301, headers: { location: '/api/v3/user2' } };
    }
  });
});

describe('nextPageOf', () => {
  it.each([
    [undefined, null],
    ['', null],
    ['<https://api.github.com/x?page=2>; rel="next"', 2],
    ['<https://api.github.com/x?page=2>; rel=next', 2],
    [
      '<https://api.github.com/x?per_page=5&page=11>; rel="next", <https://api.github.com/x?page=20>; rel="last"',
      11,
    ],
    [
      '<https://api.github.com/x?page=1>; rel="prev", <https://api.github.com/x?page=9>; rel="last"',
      null,
    ],
    [
      '<https://api.github.com/x?page=1>; rel="first", <https://api.github.com/x?page=3>; rel="next"',
      3,
    ],
    ['<https://api.github.com/x>; rel="next"', null],
    ['<https://api.github.com/x?page=0>; rel="next"', null],
    ['<https://api.github.com/x?page=abc>; rel="next"', null],
    ['<https://api.github.com/x?page=99999999>; rel="next"', null],
    ['<not a url>; rel="next"', null],
    ['garbage', null],
    ['<https://api.github.com/x?page=2>; rel="nextish"', null],
  ])('%j gives %j', (link, expected) => {
    expect(nextPageOf(link)).toBe(expected);
  });

  it('ignores the URL host (cursors are page numbers only)', () => {
    expect(nextPageOf('<https://evil.example/?page=4>; rel="next"')).toBe(4);
  });
});
