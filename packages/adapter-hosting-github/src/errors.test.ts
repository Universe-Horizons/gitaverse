import { describe, expect, it } from 'vitest';

import { secret } from '@git-averse/kernel';

import { render } from './__fixtures__/render.js';
import {
  apiMessage,
  badPayload,
  isRateLimited,
  mapFailure,
  precondition,
  retryAfterMs,
  type FailedResponse,
} from './errors.js';

const enc = (s: string): Uint8Array => new TextEncoder().encode(s);
const res = (
  status: number,
  body: unknown = {},
  headers: Record<string, string> = {},
): FailedResponse => ({
  status,
  headers,
  body: enc(typeof body === 'string' ? body : JSON.stringify(body)),
});
const ctx = { what: 'doing it', nowMs: 1_700_000_000_000 };

describe('apiMessage', () => {
  it('reads message and flattens errors', () => {
    const m = apiMessage(
      enc(
        JSON.stringify({
          message: 'Validation Failed',
          errors: [
            { resource: 'Issue', field: 'title', code: 'missing_field' },
            'plain',
            { message: 'm' },
            5,
            {},
          ],
        }),
      ),
    );
    expect(m.message).toBe('Validation Failed');
    expect(m.errors).toEqual(['Issue title missing_field', 'plain', 'm']);
  });

  it('strips HTML error pages and collapses whitespace', () => {
    expect(apiMessage(enc('<html><body><h1>Bad   gateway</h1>\n</body></html>')).message).toBe(
      'Bad gateway',
    );
  });

  it('tolerates empty bodies, JSON non-objects and invalid UTF-8', () => {
    expect(apiMessage(enc('')).message).toBe('');
    expect(apiMessage(enc('[1,2]')).message).toBe('');
    expect(apiMessage(enc('null')).message).toBe('');
    expect(apiMessage(new Uint8Array([0xff, 0xfe, 0x41])).message).toContain('A');
  });

  it('bounds huge bodies and messages', () => {
    const big = apiMessage(enc(JSON.stringify({ message: 'x'.repeat(100_000) })));
    expect(big.message.length).toBeLessThanOrEqual(303);
    expect(apiMessage(new Uint8Array(5_000_000).fill(65)).message.length).toBeLessThanOrEqual(303);
    const many = apiMessage(
      enc(JSON.stringify({ errors: Array.from({ length: 100 }, (_, i) => `e${i}`) })),
    );
    expect(many.errors).toHaveLength(10);
  });

  it('keeps unicode', () => {
    expect(apiMessage(enc(JSON.stringify({ message: 'Ungültig \u{1F680}' }))).message).toBe(
      'Ungültig \u{1F680}',
    );
  });
});

describe('rate limits', () => {
  it('detects primary, secondary and 429 limits but not plain 403', () => {
    const none = { message: '', errors: [] };
    expect(isRateLimited(res(429), none)).toBe(true);
    expect(isRateLimited(res(403, {}, { 'x-ratelimit-remaining': '0' }), none)).toBe(true);
    expect(isRateLimited(res(403, {}, { 'retry-after': '60' }), none)).toBe(true);
    expect(
      isRateLimited(res(403), { message: 'You have exceeded a secondary rate limit', errors: [] }),
    ).toBe(true);
    expect(
      isRateLimited(res(403), {
        message: 'You have triggered an abuse detection mechanism',
        errors: [],
      }),
    ).toBe(true);
    expect(
      isRateLimited(res(403), {
        message: 'Resource not accessible by personal access token',
        errors: [],
      }),
    ).toBe(false);
    expect(isRateLimited(res(403, {}, { 'x-ratelimit-remaining': '12' }), none)).toBe(false);
    expect(isRateLimited(res(404, {}, { 'x-ratelimit-remaining': '0' }), none)).toBe(false);
    expect(isRateLimited(res(500), none)).toBe(false);
  });

  it('retryAfterMs prefers Retry-After seconds, then HTTP date, then reset, then one minute', () => {
    const now = 1_700_000_000_000;
    expect(retryAfterMs({ 'retry-after': '30' }, now)).toBe(30_000);
    expect(retryAfterMs({ 'retry-after': '0' }, now)).toBe(0);
    expect(retryAfterMs({ 'retry-after': new Date(now + 5000).toUTCString() }, now)).toBe(5000);
    expect(retryAfterMs({ 'retry-after': new Date(now - 5000).toUTCString() }, now)).toBe(0);
    expect(retryAfterMs({ 'x-ratelimit-reset': String(now / 1000 + 90) }, now)).toBe(90_000);
    expect(retryAfterMs({ 'x-ratelimit-reset': String(now / 1000 - 90) }, now)).toBe(0);
    expect(retryAfterMs({}, now)).toBe(60_000);
    expect(retryAfterMs({ 'retry-after': 'soon' }, now)).toBe(60_000);
    expect(retryAfterMs({ 'retry-after': '-5' }, now)).toBe(0);
    expect(retryAfterMs({ 'retry-after': '99999999' }, now)).toBe(3_600_000);
    expect(retryAfterMs({ 'x-ratelimit-reset': 'abc' }, now)).toBe(60_000);
  });
});

describe('mapFailure', () => {
  it.each([
    [401, 'AuthFailed', false],
    [403, 'AuthFailed', false],
    [404, 'NotFound', false],
    [410, 'NotFound', false],
    [422, 'InvalidArgument', false],
    [500, 'Io', true],
    [502, 'Io', true],
    [503, 'Io', true],
    [400, 'Io', false],
    [418, 'Io', false],
    [409, 'Io', false],
  ])('status %i gives %s (retryable %s)', (status, code, retryable) => {
    const e = mapFailure(res(status, { message: 'boom' }), ctx);
    expect(e.code).toBe(code);
    expect(e.retryable).toBe(retryable);
    expect(e.details['status']).toBe(status);
  });

  it('rate limits are retryable Io with reason and retryAfterMs', () => {
    const e = mapFailure(
      res(
        403,
        { message: 'API rate limit exceeded' },
        { 'x-ratelimit-remaining': '0', 'retry-after': '42' },
      ),
      ctx,
    );
    expect(e.code).toBe('Io');
    expect(e.retryable).toBe(true);
    expect(e.details['reason']).toBe('rateLimited');
    expect(e.details['retryAfterMs']).toBe(42_000);
  });

  it('429 without headers waits a minute', () => {
    expect(mapFailure(res(429), ctx).details['retryAfterMs']).toBe(60_000);
  });

  it('422 lists the validation errors', () => {
    const e = mapFailure(
      res(422, {
        message: 'Validation Failed',
        errors: [{ resource: 'Issue', field: 'title', code: 'missing_field' }],
      }),
      ctx,
    );
    expect(render(e)).toContain('Issue title missing_field');
    expect(e.details['errors']).toEqual(['Issue title missing_field']);
  });

  it('SSO enforcement is flagged', () => {
    const e = mapFailure(
      res(
        403,
        { message: 'Resource protected by organization SAML enforcement.' },
        {
          'x-github-sso':
            'required; url=https://github.com/orgs/x/sso?authorization_request=SECRETCODE',
        },
      ),
      ctx,
    );
    expect(e.code).toBe('AuthFailed');
    expect(e.details['ssoRequired']).toBe(true);
    expect(JSON.stringify(e)).not.toContain('SECRETCODE');
  });

  it('uses the status as text when the body has no message', () => {
    expect(render(mapFailure(res(404, ''), ctx))).toContain('HTTP 404');
  });

  it('never echoes a registered secret that the server reflected', () => {
    const token = secret('ghp_FAKEreflectedtoken123456789');
    const e = mapFailure(res(401, { message: `Bad credentials for ${token}` }), ctx);
    expect(JSON.stringify(e)).not.toContain(token);
  });

  it('precondition and badPayload build the documented shapes', () => {
    const p = precondition('notMergeable', 'merging', { message: 'nope', errors: [] }, 405);
    expect(p.code).toBe('PreconditionFailed');
    expect(p.details['reason']).toBe('notMergeable');
    expect(badPayload('x', 'y').code).toBe('ParseError');
  });
});
