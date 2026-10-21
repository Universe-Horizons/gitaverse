import { describe, expect, it } from 'vitest';

import { secret } from '@git-averse/kernel';

import {
  apiMessage,
  badPayload,
  isRateLimited,
  mapFailure,
  precondition,
  retryAfterMs,
  textOf,
  type FailedResponse,
} from './errors.js';

const enc = (s: string): Uint8Array => new TextEncoder().encode(s);
const res = (status: number, body = '', headers: Record<string, string> = {}): FailedResponse => ({
  status,
  headers,
  body: enc(body),
});
const now = Date.parse('2024-01-01T00:00:00Z');

describe('apiMessage', () => {
  it('reads message and errors (strings and objects)', () => {
    expect(
      apiMessage(enc('{"message":"bad","errors":["a",{"message":"b"},{"x":1},3],"url":"u"}')),
    ).toEqual({
      message: 'bad',
      errors: ['a', 'b'],
    });
  });

  it('strips HTML and collapses whitespace for non-JSON bodies', () => {
    expect(apiMessage(enc('<html><body><h1>502   Bad\nGateway</h1></body></html>')).message).toBe(
      '502 Bad Gateway',
    );
    expect(apiMessage(enc('')).message).toBe('');
  });

  it('handles JSON of other shapes and clips long text', () => {
    expect(apiMessage(enc('[1]'))).toEqual({ message: '', errors: [] });
    expect(apiMessage(enc('"s"'))).toEqual({ message: '', errors: [] });
    expect(apiMessage(enc('null'))).toEqual({ message: '', errors: [] });
    expect(apiMessage(enc(JSON.stringify({ message: 'x'.repeat(1000) }))).message.length).toBe(303);
    expect(
      apiMessage(enc(JSON.stringify({ errors: Array.from({ length: 50 }, (_, i) => `e${i}`) })))
        .errors,
    ).toHaveLength(10);
  });

  it('only looks at the first 64 KiB of a huge body', () => {
    const big = new Uint8Array(5_000_000).fill(120);
    expect(apiMessage(big).message.length).toBeLessThanOrEqual(303);
  });

  it('decodes invalid UTF-8 with replacement characters', () => {
    expect(textOf(new Uint8Array([0x61, 0xff, 0x62]))).toBe('a�b');
  });
});

describe('isRateLimited', () => {
  it('429 always; 403 only with signals; 503 only with remaining 0; others never', () => {
    expect(isRateLimited(res(429), { message: '', errors: [] })).toBe(true);
    expect(isRateLimited(res(403), { message: 'forbidden', errors: [] })).toBe(false);
    expect(isRateLimited(res(403, '', { 'retry-after': '5' }), { message: '', errors: [] })).toBe(
      true,
    );
    expect(
      isRateLimited(res(403, '', { 'x-ratelimit-remaining': '0' }), { message: '', errors: [] }),
    ).toBe(true);
    expect(isRateLimited(res(403), { message: 'Too Many Requests', errors: [] })).toBe(true);
    expect(isRateLimited(res(503, '', { 'retry-after': '5' }), { message: '', errors: [] })).toBe(
      false,
    );
    expect(
      isRateLimited(res(503, '', { 'x-ratelimit-remaining': '0' }), { message: '', errors: [] }),
    ).toBe(true);
    expect(isRateLimited(res(500), { message: 'rate limit', errors: [] })).toBe(false);
    expect(isRateLimited(res(401), { message: 'rate limit', errors: [] })).toBe(false);
  });
});

describe('retryAfterMs', () => {
  it('seconds, fractional seconds, HTTP dates, reset epochs and defaults', () => {
    expect(retryAfterMs({ 'retry-after': '30' }, now)).toBe(30_000);
    expect(retryAfterMs({ 'retry-after': '0.5' }, now)).toBe(500);
    expect(retryAfterMs({ 'retry-after': 'Mon, 01 Jan 2024 00:01:00 GMT' }, now)).toBe(60_000);
    expect(retryAfterMs({ 'x-ratelimit-reset': String(now / 1000 + 90) }, now)).toBe(90_000);
    expect(retryAfterMs({}, now)).toBe(60_000);
    expect(retryAfterMs({ 'retry-after': 'soon' }, now)).toBe(60_000);
    expect(retryAfterMs({ 'retry-after': '' }, now)).toBe(60_000);
    expect(retryAfterMs({ 'x-ratelimit-reset': 'abc' }, now)).toBe(60_000);
  });

  it('is never negative and capped at one hour', () => {
    expect(retryAfterMs({ 'retry-after': '-5' }, now)).toBe(0);
    expect(retryAfterMs({ 'retry-after': 'Sun, 31 Dec 2023 00:00:00 GMT' }, now)).toBe(0);
    expect(retryAfterMs({ 'retry-after': '999999' }, now)).toBe(3_600_000);
    expect(retryAfterMs({ 'x-ratelimit-reset': '99999999999' }, now)).toBe(3_600_000);
  });
});

describe('mapFailure', () => {
  const ctx = { what: 'testing', nowMs: now };

  it.each([
    [401, 'AuthFailed'],
    [403, 'AuthFailed'],
    [404, 'NotFound'],
    [410, 'NotFound'],
    [422, 'InvalidArgument'],
    [500, 'Io'],
    [502, 'Io'],
    [418, 'Io'],
    [400, 'Io'],
    [409, 'Io'],
  ])('status %i is %s', (status, expected) => {
    expect(mapFailure(res(status, '{"message":"m"}'), ctx).code).toBe(expected);
  });

  it('5xx and rate limits are retryable; 4xx are not', () => {
    expect(mapFailure(res(500), ctx).retryable).toBe(true);
    expect(mapFailure(res(429), ctx).retryable).toBe(true);
    expect(mapFailure(res(418), ctx).retryable).toBe(false);
    expect(mapFailure(res(404), ctx).retryable).toBeFalsy();
  });

  it('a 422 lists the field errors; details carry the status and what', () => {
    const e = mapFailure(res(422, '{"message":"Validation","errors":["Title empty"]}'), ctx);
    expect(e.details['errors']).toEqual(['Title empty']);
    expect(e.details['status']).toBe(422);
    expect(e.details['what']).toBe('testing');
    expect(JSON.stringify(e.message.params)).toContain('Title empty');
  });

  it('a rate limit has reason and retryAfterMs', () => {
    const e = mapFailure(res(429, '', { 'retry-after': '7' }), ctx);
    expect(e.details['reason']).toBe('rateLimited');
    expect(e.details['retryAfterMs']).toBe(7000);
    expect(e.message.params?.['seconds']).toBe(7);
  });

  it('an empty error body falls back to the status line', () => {
    expect(mapFailure(res(404), ctx).message.params?.['text']).toBe('HTTP 404');
  });

  it('redacts registered secrets echoed by the server', () => {
    const t = 'tok-9f8e7d6c5b4a';
    secret(t);
    const e = mapFailure(res(401, JSON.stringify({ message: `bad ${t}` })), ctx);
    expect(JSON.stringify(e)).not.toContain(t);
  });
});

describe('precondition and badPayload', () => {
  it('carry a machine-readable reason', () => {
    const p = precondition('headChanged', 'merging', { message: '', errors: [] }, 409);
    expect(p.code).toBe('PreconditionFailed');
    expect(p.details).toMatchObject({ reason: 'headChanged', status: 409, what: 'merging' });
    expect(p.message.params?.['text']).toBe('headChanged');
    expect(
      precondition('x', 'w', { message: 'server says no', errors: [] }, 405).message.params?.[
        'text'
      ],
    ).toBe('server says no');
    expect(badPayload('listing', 'oops').code).toBe('ParseError');
  });
});
