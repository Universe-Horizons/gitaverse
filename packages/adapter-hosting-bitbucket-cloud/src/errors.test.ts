import { describe, expect, it } from 'vitest';

import type { HttpResponse } from '@git-averse/ports';

import { errorFromResponse, isRateLimited, retryAfterMs, serverMessage } from './errors.js';

const enc = new TextEncoder();
const res = (
  status: number,
  body: unknown = '',
  headers: Record<string, string> = {},
): HttpResponse => ({
  status,
  headers,
  body: enc.encode(typeof body === 'string' ? body : JSON.stringify(body)),
  url: 'https://api.bitbucket.org/2.0/x',
});
const NOW = Date.parse('2024-01-01T00:00:00Z');
const map = (r: HttpResponse) => errorFromResponse(r, NOW, 'GET /2.0/x');

describe('retryAfterMs', () => {
  it('reads seconds and HTTP dates, clamps and ignores junk', () => {
    expect(retryAfterMs({ 'retry-after': '120' }, NOW)).toBe(120_000);
    expect(retryAfterMs({ 'retry-after': ' 0 ' }, NOW)).toBe(0);
    expect(retryAfterMs({ 'retry-after': 'Mon, 01 Jan 2024 00:00:30 GMT' }, NOW)).toBe(30_000);
    expect(retryAfterMs({ 'retry-after': 'Sun, 31 Dec 2023 23:00:00 GMT' }, NOW)).toBe(0);
    expect(retryAfterMs({ 'retry-after': '999999999' }, NOW)).toBe(3_600_000);
    expect(retryAfterMs({ 'retry-after': 'soon' }, NOW)).toBeUndefined();
    expect(retryAfterMs({ 'retry-after': '-5' }, NOW)).toBeUndefined();
    expect(retryAfterMs({}, NOW)).toBeUndefined();
  });
});

describe('serverMessage', () => {
  it('joins message, detail and field errors and shortens', () => {
    expect(
      serverMessage(
        enc.encode(
          JSON.stringify({
            error: {
              message: 'Bad',
              detail: 'why',
              fields: { title: ['required', 'short'], n: 3 },
            },
          }),
        ),
      ),
    ).toBe('Bad why title: required; short');
    expect(serverMessage(enc.encode('{"message":"top level"}'))).toBe('top level');
    expect(serverMessage(enc.encode('<html>'))).toBeUndefined();
    expect(serverMessage(enc.encode('[]'))).toBeUndefined();
    expect(
      serverMessage(enc.encode(JSON.stringify({ error: { message: 'x'.repeat(1000) } })))?.length,
    ).toBe(303);
  });
});

describe('errorFromResponse', () => {
  it.each([
    [401, 'AuthFailed', false],
    [403, 'AuthFailed', false],
    [404, 'NotFound', false],
    [400, 'InvalidArgument', false],
    [409, 'PreconditionFailed', false],
    [422, 'InvalidArgument', false],
    [429, 'Io', true],
    [500, 'Io', true],
    [502, 'Io', true],
    [503, 'Io', true],
    [408, 'Io', true],
    [418, 'Io', false],
    [301, 'Io', false],
  ])('status %i is %s (retryable %s)', (status, code, retryable) => {
    const e = map(res(status, { error: { message: 'm' } }));
    expect(e.code).toBe(code);
    expect(e.retryable).toBe(retryable);
    expect(e.details['status']).toBe(status);
    expect(e.details['request']).toBe('GET /2.0/x');
  });

  it('rate limits carry reason and retryAfterMs, with a default', () => {
    const a = map(res(429, '', { 'retry-after': '7' }));
    expect(a.details).toMatchObject({ reason: 'rateLimited', retryAfterMs: 7000 });
    const b = map(res(429));
    expect(b.details['retryAfterMs']).toBe(60_000);
    const c = map(res(403, '', { 'retry-after': '3' }));
    expect(c.code).toBe('Io');
    expect(c.details['reason']).toBe('rateLimited');
    expect(isRateLimited(res(403))).toBe(false);
  });

  it('a 400 that says the thing exists is alreadyExists', () => {
    const e = map(
      res(400, { error: { message: 'Repository with this Slug and Owner already exists' } }),
    );
    expect(e.code).toBe('PreconditionFailed');
    expect(e.details['reason']).toBe('alreadyExists');
  });

  it('a missing issue tracker is Unsupported, any other 404 is NotFound', () => {
    expect(map(res(404, { error: { message: 'Repository has no issue tracker.' } })).code).toBe(
      'Unsupported',
    );
    expect(
      map(res(404, { error: { message: 'Issue tracker is disabled' } })).details['feature'],
    ).toBe('issues');
    expect(map(res(404, 'not json')).code).toBe('NotFound');
  });

  it('includes the server text and redacts credentials echoed by the server', () => {
    const e = map(res(401, { error: { message: 'bad token ?access_token=abc123def&x=1' } }));
    expect(e.message.fallback).toContain('bad token');
    expect(e.message.fallback).not.toContain('abc123def');
  });
});
