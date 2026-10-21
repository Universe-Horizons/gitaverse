import { describe, expect, it } from 'vitest';

import { secret } from '@git-averse/kernel';

import {
  isRateLimited,
  mapHttpError,
  parseRetryAfter,
  retryAfterMs,
  serverMessage,
  type RawResponse,
} from './errors.js';

const NOW = 1_700_000_000_000;
const res = (status: number, body = '', headers: Record<string, string> = {}): RawResponse => ({
  status,
  headers,
  text: body,
});

describe('serverMessage', () => {
  it('reads string, array and object messages and the error fields', () => {
    expect(serverMessage('{"message":"404 Project Not Found"}')).toBe('404 Project Not Found');
    expect(serverMessage('{"message":["a","b"]}')).toBe('a; b');
    expect(serverMessage('{"message":{"title":["is too long"],"base":["bad"]}}')).toContain(
      'title is too long',
    );
    expect(serverMessage('{"error":"invalid_token","error_description":"expired"}')).toBe(
      'invalid_token; expired',
    );
  });

  it('is empty for non-JSON, non-objects and unknown shapes; caps and collapses', () => {
    expect(serverMessage('<html>502</html>')).toBe('');
    expect(serverMessage('[1]')).toBe('');
    expect(serverMessage('null')).toBe('');
    expect(serverMessage('{"message":42}')).toBe('');
    expect(serverMessage('{"message":"a\\n\\n  b"}')).toBe('a b');
    const long = serverMessage(JSON.stringify({ message: 'x'.repeat(5000) }));
    expect(long.length).toBeLessThanOrEqual(303);
    expect(long.endsWith('...')).toBe(true);
  });

  it('stops descending into deeply nested messages', () => {
    expect(serverMessage('{"message":{"a":{"b":{"c":{"d":["deep"]}}}}}')).toBe('');
  });
});

describe('retry-after', () => {
  it('parses seconds and HTTP dates, clamps, and rejects junk', () => {
    expect(parseRetryAfter('30', NOW)).toBe(30_000);
    expect(parseRetryAfter(' 0 ', NOW)).toBe(0);
    expect(parseRetryAfter(new Date(NOW + 5000).toUTCString(), NOW)).toBe(5000);
    expect(parseRetryAfter(new Date(NOW - 5000).toUTCString(), NOW)).toBe(0);
    expect(parseRetryAfter('999999999', NOW)).toBe(3_600_000);
    expect(parseRetryAfter('soon', NOW)).toBeUndefined();
    expect(parseRetryAfter('-5', NOW)).toBeUndefined();
    expect(parseRetryAfter(undefined, NOW)).toBeUndefined();
  });

  it('falls back to RateLimit-Reset (epoch seconds), then to a minute', () => {
    expect(retryAfterMs({ 'retry-after': '3' }, NOW)).toBe(3000);
    expect(retryAfterMs({ 'ratelimit-reset': String(NOW / 1000 + 12) }, NOW)).toBe(12_000);
    expect(retryAfterMs({ 'ratelimit-reset': String(NOW / 1000 - 12) }, NOW)).toBe(0);
    expect(retryAfterMs({ 'ratelimit-reset': 'x' }, NOW)).toBe(60_000);
    expect(retryAfterMs({}, NOW)).toBe(60_000);
  });
});

describe('mapHttpError', () => {
  it('429 is a retryable Io with reason and retryAfterMs', () => {
    const e = mapHttpError(res(429, '{"message":"Retry later"}', { 'retry-after': '7' }), NOW);
    expect(e.code).toBe('Io');
    expect(e.retryable).toBe(true);
    expect(e.details['reason']).toBe('rateLimited');
    expect(e.details['retryAfterMs']).toBe(7000);
  });

  it('403 with Retry-After is a rate limit, 403 without is AuthFailed', () => {
    expect(isRateLimited(res(403, '', { 'retry-after': '1' }))).toBe(true);
    expect(mapHttpError(res(403, '{"message":"403 Forbidden"}'), NOW).code).toBe('AuthFailed');
    expect(mapHttpError(res(401), NOW).code).toBe('AuthFailed');
  });

  it('maps the remaining statuses', () => {
    expect(mapHttpError(res(404), NOW).code).toBe('NotFound');
    expect(mapHttpError(res(400, '{"message":"title is missing"}'), NOW).code).toBe(
      'InvalidArgument',
    );
    expect(mapHttpError(res(422), NOW).code).toBe('InvalidArgument');
    const dup = mapHttpError(res(400, '{"message":{"name":["has already been taken"]}}'), NOW);
    expect(dup.code).toBe('PreconditionFailed');
    expect(dup.details['reason']).toBe('alreadyExists');
    expect(
      mapHttpError(res(405, '{"message":"405 Method Not Allowed"}'), NOW).details['reason'],
    ).toBe('notMergeable');
    expect(
      mapHttpError(res(406, '{"message":"Cannot merge a draft"}'), NOW).details['reason'],
    ).toBe('draft');
    expect(mapHttpError(res(409, '{"message":"SHA does not match"}'), NOW).details['reason']).toBe(
      'conflict',
    );
    expect(
      mapHttpError(res(409, '{"message":"Another open merge request already exists"}'), NOW)
        .details['reason'],
    ).toBe('alreadyExists');
    const server = mapHttpError(res(502, '<html>'), NOW);
    expect(server.code).toBe('Io');
    expect(server.retryable).toBe(true);
    expect(mapHttpError(res(302), NOW).message.fallback).toContain('redirect');
    expect(mapHttpError(res(302), NOW).retryable).toBe(false);
    const other = mapHttpError(res(418), NOW);
    expect(other.code).toBe('Io');
    expect(other.retryable).toBe(false);
  });

  it('never carries a registered token from the server text', () => {
    const token = secret('glpat-LEAKY-1234567890');
    const e = mapHttpError(res(401, JSON.stringify({ message: `bad ${token}` })), NOW);
    expect(JSON.stringify(e)).not.toContain(token);
  });
});
