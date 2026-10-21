import * as fc from 'fast-check';
import { describe, expect, it } from 'vitest';

import { AppError, ok, secret } from '@git-averse/kernel';
import { FakeHttpClient, RecordingLogger } from '@git-averse/testing';

import { InstantClock } from './__fixtures__/fake-bitbucket.js';
import { bad, code, val } from './__fixtures__/helpers.js';
import { BitbucketApi, authorization, base64Utf8 } from './api.js';
import type { ProviderContext } from './provider-types.js';

function setup(tok: string | null = 'ann:pw') {
  const http = new FakeHttpClient();
  const clock = new InstantClock();
  const ctx: ProviderContext = {
    http,
    clock,
    logger: new RecordingLogger(),
    host: 'bitbucket.org',
    token: () => Promise.resolve(ok(tok === null ? null : secret(tok))),
  };
  return {
    http,
    clock,
    api: new BitbucketApi(ctx),
    url: (p: string) => `https://api.bitbucket.org/2.0${p}`,
  };
}

const jsonBody = '{"ok":true}';
const transient = (retryable: boolean) => ({
  error: AppError.create({ code: 'Io', retryable, message: { key: 'x', fallback: 'net down' } }),
});

describe('authorization header', () => {
  it('base64Utf8 equals Buffer for arbitrary text', () => {
    fc.assert(
      fc.property(
        fc.string({ unit: 'binary' }),
        (s) => base64Utf8(s) === Buffer.from(s, 'utf8').toString('base64'),
      ),
    );
    expect(base64Utf8('')).toBe('');
    expect(base64Utf8('é')).toBe('w6k=');
  });

  it('chooses Basic for user:password and Bearer otherwise, as a Secret', () => {
    expect(authorization(secret('u:p'))).toBe(`Basic ${btoa('u:p')}`);
    expect(authorization(secret('abc.def_ghi-123'))).toBe('Bearer abc.def_ghi-123');
    // An app password that itself contains ':' still splits on the first one server-side.
    expect(authorization(secret('u:p:q'))).toBe(`Basic ${btoa('u:p:q')}`);
  });
});

describe('url handling', () => {
  it('builds URLs with repeated and dropped query keys', () => {
    const { api } = setup();
    expect(api.url('/x', { a: 1, b: ['x', 'y z'], c: undefined })).toBe(
      'https://api.bitbucket.org/2.0/x?a=1&b=x&b=y+z',
    );
  });

  it('isApiUrl accepts only the API root', () => {
    const { api } = setup();
    expect(api.root).toBe('https://api.bitbucket.org/2.0');
    for (const u of ['https://api.bitbucket.org/2.0', 'https://api.bitbucket.org/2.0/user?x=1'])
      expect(api.isApiUrl(u)).toBe(true);
    for (const u of [
      'https://api.bitbucket.org/2.0x/user',
      'https://api.bitbucket.org/',
      'http://api.bitbucket.org/2.0/user',
      'https://api.bitbucket.org:444/2.0/user',
      'https://u:p@api.bitbucket.org/2.0/user',
      'https://api.bitbucket.org.evil/2.0/user',
      'ftp://api.bitbucket.org/2.0',
      '//api.bitbucket.org/2.0',
      '',
    ]) {
      expect(api.isApiUrl(u), u).toBe(false);
    }
  });

  it('refuses to send a request to a foreign URL', async () => {
    const { api, http } = setup();
    expect(code(await api.raw({ method: 'GET', url: 'https://evil.example/' }))).toBe(
      'InvalidArgument',
    );
    expect(http.requests).toHaveLength(0);
  });
});

describe('retry with backoff', () => {
  it('retries a GET after 503 with 200 ms backoff', async () => {
    const { api, http, clock, url } = setup();
    let n = 0;
    http.route(/./, () => (++n < 2 ? { status: 503 } : { status: 200, body: jsonBody }));
    expect(val(await api.json({ method: 'GET', url: url('/x') }))).toEqual({ ok: true });
    expect(n).toBe(2);
    expect(clock.waits).toEqual([200]);
  });

  it('gives up after three attempts with growing waits and reports the 503', async () => {
    const { api, http, clock, url } = setup();
    http.route(/./, { status: 503 });
    const e = bad(await api.json({ method: 'GET', url: url('/x') }));
    expect(e.code).toBe('Io');
    expect(e.retryable).toBe(true);
    expect(e.details['status']).toBe(503);
    expect(http.requests).toHaveLength(3);
    expect(clock.waits).toEqual([200, 800]);
  });

  it('retries retryable transport errors but not permanent ones', async () => {
    const a = setup();
    let n = 0;
    a.http.route(/./, () => (++n < 3 ? transient(true) : { status: 200, body: jsonBody }));
    val(await a.api.json({ method: 'GET', url: a.url('/x') }));
    expect(n).toBe(3);
    const b = setup();
    b.http.route(/./, transient(false));
    expect(code(await b.api.json({ method: 'GET', url: b.url('/x') }))).toBe('Io');
    expect(b.http.requests).toHaveLength(1);
  });

  it('never retries 4xx or writes (unless asked)', async () => {
    const a = setup();
    a.http.route(/./, { status: 404 });
    await a.api.json({ method: 'GET', url: a.url('/x') });
    expect(a.http.requests).toHaveLength(1);
    const b = setup();
    b.http.route(/./, { status: 503 });
    await b.api.json({ method: 'POST', url: b.url('/x') });
    expect(b.http.requests).toHaveLength(1);
    const c = setup();
    c.http.route(/./, { status: 503 });
    await c.api.json({ method: 'POST', url: c.url('/x'), retry: true });
    expect(c.http.requests).toHaveLength(3);
  });

  it('sleeps through a short Retry-After and surfaces a long one', async () => {
    const a = setup();
    let n = 0;
    a.http.route(/./, () =>
      ++n < 2 ? { status: 429, headers: { 'Retry-After': '2' } } : { status: 200, body: jsonBody },
    );
    val(await a.api.json({ method: 'GET', url: a.url('/x') }));
    expect(a.clock.waits).toEqual([2000]);
    const b = setup();
    b.http.route(/./, { status: 429, headers: { 'Retry-After': '30' } });
    const e = bad(await b.api.json({ method: 'GET', url: b.url('/x') }));
    expect(e.details).toMatchObject({ reason: 'rateLimited', retryAfterMs: 30_000 });
    expect(b.http.requests).toHaveLength(1);
    expect(b.clock.waits).toEqual([]);
    const c = setup();
    c.http.route(/./, { status: 429 });
    expect(bad(await c.api.json({ method: 'GET', url: c.url('/x') })).details['retryAfterMs']).toBe(
      60_000,
    );
    expect(c.http.requests).toHaveLength(1);
  });

  it('503 with a Retry-After beyond the inline limit is returned without sleeping', async () => {
    const a = setup();
    a.http.route(/./, { status: 503, headers: { 'retry-after': '120' } });
    expect(code(await a.api.json({ method: 'GET', url: a.url('/x') }))).toBe('Io');
    expect(a.http.requests).toHaveLength(1);
  });

  it('cancelling during the backoff sleep returns Cancelled and stops', async () => {
    const a = setup();
    a.http.route(/./, { status: 503 });
    const ac = new AbortController();
    a.http.route(/./, () => {
      ac.abort();
      return { status: 503 };
    });
    const r = await a.api.json({ method: 'GET', url: a.url('/x') }, { signal: ac.signal });
    expect(code(r)).toBe('Cancelled');
    expect(a.http.requests).toHaveLength(1);
  });

  it('an already aborted signal makes no request', async () => {
    const a = setup();
    a.http.route(/./, { status: 200 });
    const ac = new AbortController();
    ac.abort();
    expect(code(await a.api.raw({ method: 'GET', url: a.url('/x') }, { signal: ac.signal }))).toBe(
      'Cancelled',
    );
    expect(a.http.requests).toHaveLength(0);
  });

  it('sleep releases its timer when aborted', async () => {
    const a = setup();
    const ac = new AbortController();
    const p = a.api.sleep(1_000_000, { signal: ac.signal });
    ac.abort();
    expect(code(await p)).toBe('Cancelled');
  });
});

describe('redirects', () => {
  it('follows same-origin redirects for GET, resolving relative locations, keeping auth', async () => {
    const { api, http, url } = setup();
    http.route(url('/a'), { status: 301, headers: { location: '/2.0/b' } });
    http.route(url('/b'), { status: 200, body: jsonBody });
    expect(val(await api.json({ method: 'GET', url: url('/a') }))).toEqual({ ok: true });
    expect(http.requests.map((r) => r.url)).toEqual([url('/a'), url('/b')]);
    expect(http.requests.every((r) => r.headers?.['authorization'] !== undefined)).toBe(true);
  });

  it('refuses a redirect to another origin without sending the credentials there', async () => {
    const { api, http, url } = setup();
    http.route(url('/a'), { status: 302, headers: { location: 'https://evil.example/steal' } });
    http.route(/evil/, { status: 200 });
    const e = bad(await api.json({ method: 'GET', url: url('/a') }));
    expect(e.code).toBe('Io');
    expect(e.retryable).toBe(false);
    expect(http.requests).toHaveLength(1);
  });

  it('gives up on a redirect loop', async () => {
    const { api, http, url } = setup();
    http.route(/./, { status: 302, headers: { location: url('/loop') } });
    expect(code(await api.json({ method: 'GET', url: url('/loop') }))).toBe('Io');
    expect(http.requests.length).toBeLessThanOrEqual(7);
  });

  it('does not follow redirects of writes and ignores a malformed Location', async () => {
    const a = setup();
    a.http.route(/./, { status: 307, headers: { location: a.url('/b') } });
    expect(code(await a.api.json({ method: 'POST', url: a.url('/a'), body: '{}' }))).toBe('Io');
    expect(a.http.requests).toHaveLength(1);
    const b = setup();
    b.http.route(/./, { status: 302, headers: { location: 'http://[bad' } });
    expect(code(await b.api.json({ method: 'GET', url: b.url('/a') }))).toBe('Io');
  });
});

describe('decoding', () => {
  it('empty, non-JSON and truncated bodies are ParseError', async () => {
    for (const body of ['', '<html>oops</html>', '{"a":']) {
      const { api, http, url } = setup();
      http.route(/./, { status: 200, body });
      expect(code(await api.json({ method: 'GET', url: url('/x') })), body).toBe('ParseError');
    }
  });

  it('send maps 204 and empty bodies to undefined and rejects garbage', async () => {
    const a = setup();
    a.http.route(/./, { status: 204 });
    expect(val(await a.api.send('DELETE', a.url('/x'), undefined))).toBeUndefined();
    const b = setup();
    b.http.route(/./, { status: 200, body: 'garbage' });
    expect(code(await b.api.send('POST', b.url('/x'), { a: 1 }))).toBe('ParseError');
    expect(b.http.requests[0]?.body).toBe('{"a":1}');
    expect(b.http.requests[0]?.headers?.['content-type']).toBe('application/json');
  });

  it('bodies are sent as JSON text with unicode intact', async () => {
    const a = setup();
    a.http.route(/./, { status: 200, body: jsonBody });
    await a.api.send('POST', a.url('/x'), { t: 'héllo \u{1F600}\r\n' });
    expect(JSON.parse(String(a.http.requests[0]?.body))).toEqual({ t: 'héllo \u{1F600}\r\n' });
  });

  it('caps the response size and passes it to the client', async () => {
    const a = setup();
    a.http.route(/./, { status: 200, body: new Uint8Array(100) });
    const r = await a.api.raw({ method: 'GET', url: a.url('/x'), maxBytes: 10 });
    expect(code(r)).toBe('Io');
    expect(a.http.requests[0]?.maxResponseBytes).toBe(10);
  });
});
