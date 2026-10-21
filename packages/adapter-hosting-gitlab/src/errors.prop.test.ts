import * as fc from 'fast-check';
import { describe, expect, it } from 'vitest';

import { secret } from '@git-averse/kernel';

import { mapHttpError, parseRetryAfter, serverMessage } from './errors.js';

describe('errors (property)', () => {
  it('mapHttpError is total, never leaks a registered token and keeps conventions', () => {
    const token = secret('glpat-PROP-SECRET-xyz');
    fc.assert(
      fc.property(
        fc.integer({ min: 100, max: 599 }),
        fc.string({ maxLength: 200 }),
        fc.dictionary(
          fc.constantFrom('retry-after', 'ratelimit-reset', 'x'),
          fc.string({ maxLength: 12 }),
        ),
        fc.boolean(),
        (status, text, headers, embed) => {
          const body = embed ? `${text}${token}${text}` : text;
          const e = mapHttpError(
            { status, headers, text: JSON.stringify({ message: body }) },
            1e12,
          );
          expect(JSON.stringify(e)).not.toContain(token);
          if (status === 401) expect(e.code).toBe('AuthFailed');
          if (status === 404) expect(e.code).toBe('NotFound');
          if (status >= 500) expect(e.retryable).toBe(true);
          if (status === 429) expect(typeof e.details['retryAfterMs']).toBe('number');
        },
      ),
    );
  });

  it('serverMessage and parseRetryAfter never throw', () => {
    fc.assert(
      fc.property(fc.string(), (s) => {
        expect(typeof serverMessage(s)).toBe('string');
        const w = parseRetryAfter(s, 0);
        expect(w === undefined || (w >= 0 && w <= 3_600_000)).toBe(true);
      }),
    );
  });
});
