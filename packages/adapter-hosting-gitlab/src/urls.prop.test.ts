import * as fc from 'fast-check';
import { describe, expect, it } from 'vitest';

import { decodeCursor, encodeCursor, pageParams, projectPath, withQuery } from './urls.js';

// eslint-disable-next-line no-control-regex -- generated names must not contain control characters
const hasControl = (s: string): boolean => /[\u0000-\u001f\u007f\\]/.test(s);

const segment = fc
  .string({ minLength: 1, maxLength: 12 })
  .filter((s) => !s.includes('/') && s !== '.' && s !== '..' && !hasControl(s));

describe('urls (property)', () => {
  it('project paths are a single path segment that decodes to owner/name', () => {
    fc.assert(
      fc.property(fc.array(segment, { minLength: 1, maxLength: 4 }), segment, (owners, name) => {
        const owner = owners.join('/');
        const r = projectPath({ host: 'h', owner, name });
        expect(r.ok).toBe(true);
        if (!r.ok) return;
        const rest = r.value.slice('projects/'.length);
        expect(rest).not.toMatch(/[/?#\s]/);
        expect(decodeURIComponent(rest)).toBe(`${owner}/${name}`);
      }),
    );
  });

  it('cursors round-trip for every valid page', () => {
    fc.assert(
      fc.property(fc.integer({ min: 1, max: 999_999 }), (n) => {
        expect(decodeCursor(encodeCursor(n))).toBe(n);
      }),
    );
  });

  it('decodeCursor never throws and only accepts what encodeCursor makes', () => {
    fc.assert(
      fc.property(fc.string({ maxLength: 20 }), (s) => {
        const page = decodeCursor(s);
        if (page !== undefined) expect(encodeCursor(page)).toBe(s);
      }),
    );
  });

  it('pageParams always yields 1 <= per_page <= 100 and a positive page', () => {
    fc.assert(
      fc.property(fc.double({ noNaN: false }), (perPage) => {
        const r = pageParams({ perPage });
        expect(r.ok).toBe(true);
        if (r.ok) {
          expect(r.value.per_page).toBeGreaterThanOrEqual(1);
          expect(r.value.per_page).toBeLessThanOrEqual(100);
          expect(r.value.page).toBeGreaterThanOrEqual(1);
        }
      }),
    );
  });

  it('withQuery output parses back to the defined values', () => {
    fc.assert(
      fc.property(
        fc.dictionary(
          fc.stringMatching(/^[a-z_]{1,8}$/),
          fc.string({ minLength: 1, maxLength: 10 }),
        ),
        (query) => {
          const url = withQuery('x', query);
          const parsed = new URLSearchParams(
            url.includes('?') ? url.slice(url.indexOf('?') + 1) : '',
          );
          expect(Object.fromEntries(parsed)).toEqual(query);
        },
      ),
    );
  });
});
