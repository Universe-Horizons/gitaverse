import { describe, expect, it } from 'vitest';

import { secret } from '@git-averse/kernel';

import { errCode, unwrapOk } from '../__fixtures__/helpers.js';

import { FakeHttpClient } from './fake-http-client.js';

const text = (b: Uint8Array): string => new TextDecoder().decode(b);

describe('FakeHttpClient', () => {
  it('serves an exact-URL route with lower-cased headers and the request URL', async () => {
    const h = new FakeHttpClient();
    h.route('https://example.com/a.png', {
      status: 200,
      headers: { 'Content-Type': 'image/png', ETag: 'x' },
      body: new Uint8Array([1, 2, 3]),
    });
    const r = unwrapOk(await h.request({ method: 'GET', url: 'https://example.com/a.png' }));
    expect(r).toEqual({
      status: 200,
      headers: { 'content-type': 'image/png', etag: 'x' },
      body: new Uint8Array([1, 2, 3]),
      url: 'https://example.com/a.png',
    });
  });

  it('string bodies are UTF-8; empty body by default; url override for redirects', async () => {
    const h = new FakeHttpClient();
    h.route(/\/text$/, { status: 200, body: 'héllo' });
    h.route(/\/empty$/, { status: 204, url: 'https://final.example/empty' });
    expect(text(unwrapOk(await h.request({ method: 'GET', url: 'http://x/text' })).body)).toBe(
      'héllo',
    );
    const empty = unwrapOk(await h.request({ method: 'GET', url: 'http://x/empty' }));
    expect(empty.body).toEqual(new Uint8Array(0));
    expect(empty.url).toBe('https://final.example/empty');
  });

  it('non-2xx statuses are Ok', async () => {
    const h = new FakeHttpClient();
    h.route(/./, { status: 404 });
    expect(unwrapOk(await h.request({ method: 'GET', url: 'https://x/' })).status).toBe(404);
  });

  it('the most recently added matching route wins', async () => {
    const h = new FakeHttpClient();
    h.route(/example/, { status: 200, body: 'default' });
    h.route('https://example.com/special', { status: 200, body: 'override' });
    const special = await h.request({ method: 'GET', url: 'https://example.com/special' });
    const other = await h.request({ method: 'GET', url: 'https://example.com/other' });
    expect(text(unwrapOk(special).body)).toBe('override');
    expect(text(unwrapOk(other).body)).toBe('default');
  });

  it('method + url matchers and predicates', async () => {
    const h = new FakeHttpClient();
    h.route({ url: 'https://h/api' }, { status: 200 });
    h.route({ method: 'POST', url: /api/ }, { status: 201 });
    h.route((req) => req.headers?.['x-test'] !== undefined, { status: 418 });
    expect(unwrapOk(await h.request({ method: 'POST', url: 'https://h/api' })).status).toBe(201);
    expect(unwrapOk(await h.request({ method: 'GET', url: 'https://h/api' })).status).toBe(200);
    expect(
      unwrapOk(await h.request({ method: 'GET', url: 'https://z/', headers: { 'x-test': '1' } }))
        .status,
    ).toBe(418);
  });

  it('routes can answer with a function of the request or an error', async () => {
    const h = new FakeHttpClient();
    h.route(/echo/, (req) => ({ status: 200, body: `${req.method} ${String(req.body)}` }));
    h.route(/down/, { error: 'Io' });
    h.route(/slow/, (req) => (req.method === 'HEAD' ? { status: 200 } : { error: 'Timeout' }));
    const echo = await h.request({ method: 'PUT', url: 'https://h/echo', body: 'x' });
    expect(text(unwrapOk(echo).body)).toBe('PUT x');
    expect(errCode(await h.request({ method: 'GET', url: 'https://h/down' }))).toBe('Io');
    expect(errCode(await h.request({ method: 'GET', url: 'https://h/slow' }))).toBe('Timeout');
    expect((await h.request({ method: 'HEAD', url: 'https://h/slow' })).ok).toBe(true);
  });

  it('unmatched requests are Err(Io) and listed', async () => {
    const h = new FakeHttpClient();
    const r = await h.request({ method: 'GET', url: 'https://nowhere.example/' });
    expect(errCode(r)).toBe('Io');
    expect(h.unmatched.map((x) => x.url)).toEqual(['https://nowhere.example/']);
  });

  it('malformed and non-http URLs are InvalidArgument', async () => {
    const h = new FakeHttpClient();
    h.route(() => true, { status: 200 });
    expect(errCode(await h.request({ method: 'GET', url: 'not a url' }))).toBe('InvalidArgument');
    expect(errCode(await h.request({ method: 'GET', url: 'file:///etc/passwd' }))).toBe(
      'InvalidArgument',
    );
    expect(errCode(await h.request({ method: 'GET', url: '/relative' }))).toBe('InvalidArgument');
  });

  it('enforces maxResponseBytes', async () => {
    const h = new FakeHttpClient();
    h.route(/./, { status: 200, body: new Uint8Array(10) });
    const url = 'https://h/x';
    expect(errCode(await h.request({ method: 'GET', url, maxResponseBytes: 9 }))).toBe('Io');
    expect((await h.request({ method: 'GET', url, maxResponseBytes: 10 })).ok).toBe(true);
  });

  it('an aborted signal is Cancelled; every request is recorded (secrets kept as given)', async () => {
    const h = new FakeHttpClient();
    h.route(/./, { status: 200 });
    const ac = new AbortController();
    ac.abort();
    const token = secret('t0k3n');
    const req = { method: 'GET' as const, url: 'https://h/', headers: { authorization: token } };
    expect(errCode(await h.request(req, { signal: ac.signal }))).toBe('Cancelled');
    await h.request(req);
    expect(h.requests).toHaveLength(2);
    expect(h.requests[1]?.headers?.['authorization']).toBe(token);
  });

  it('returned bodies are copies', async () => {
    const h = new FakeHttpClient();
    const body = new Uint8Array([1]);
    h.route(/./, { status: 200, body });
    const r = unwrapOk(await h.request({ method: 'GET', url: 'https://h/' }));
    r.body[0] = 9;
    expect(body[0]).toBe(1);
  });
});
