import * as fc from 'fast-check';
import { describe, expect, it } from 'vitest';

import { checkRef, encodePath, parseCursor, repoPath, resolveEndpoints } from './config.js';

describe('config properties', () => {
  it('repoPath output never has more than one slash or a dot segment', () => {
    fc.assert(
      fc.property(fc.string({ unit: 'binary' }), fc.string({ unit: 'binary' }), (owner, name) => {
        const r = repoPath({ host: 'github.com', owner, name });
        if (!r.ok) return;
        expect(r.value.split('/')).toHaveLength(2);
        expect(r.value.split('/').every((s) => s !== '.' && s !== '..' && s !== '')).toBe(true);
        expect(r.value).toMatch(/^[A-Za-z0-9._%-]+\/[A-Za-z0-9._%-]+$/);
      }),
    );
  });

  it('encodePath round-trips through decodeURIComponent per segment', () => {
    fc.assert(
      fc.property(
        fc.array(fc.string({ unit: 'grapheme' }), { minLength: 1, maxLength: 5 }),
        (segments) => {
          const clean = segments.map((s) => s.replace(/\//g, '_'));
          const enc = encodePath(clean.join('/'));
          expect(enc.split('/').map(decodeURIComponent)).toEqual(clean);
          expect(enc).not.toMatch(/[\s?#]/);
        },
      ),
    );
  });

  it('accepted refs never contain characters that break a URL path or search query', () => {
    fc.assert(
      fc.property(fc.string({ unit: 'binary' }), (ref) => {
        if (checkRef(ref).ok) expect(ref).not.toMatch(/[\s:?*[\\^~]/);
      }),
    );
  });

  it('parseCursor accepts exactly canonical page numbers', () => {
    fc.assert(
      fc.property(fc.string(), (s) => {
        const r = parseCursor(s);
        if (r.ok) expect(String(r.value)).toBe(s);
      }),
    );
    fc.assert(fc.property(fc.integer({ min: 1, max: 999_999 }), (n) => parseCursor(String(n)).ok));
  });

  it('resolveEndpoints never throws and keeps every URL inside one origin', () => {
    fc.assert(
      fc.property(fc.string(), fc.option(fc.webUrl(), { nil: undefined }), (host, base) => {
        const r = resolveEndpoints(host, base);
        if (!r.ok) return;
        expect(
          r.value.rest.startsWith(`${r.value.origin}/`) || r.value.rest === r.value.origin,
        ).toBe(true);
        expect(r.value.graphql.startsWith(`${r.value.origin}/`)).toBe(true);
      }),
    );
  });
});
