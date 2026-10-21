import * as fc from 'fast-check';
import { describe, expect, it } from 'vitest';

import {
  parseDcRemotePath,
  queryString,
  repoPath,
  resolveServerBase,
  stripUserinfo,
  validSegment,
} from './urls.js';
import { truncate } from './util.js';

describe('urls (properties)', () => {
  it('parseDcRemotePath never throws and only returns valid segments', () => {
    fc.assert(
      fc.property(fc.string(), fc.constantFrom('https', 'http', 'ssh', 'git'), (path, scheme) => {
        const id = parseDcRemotePath({ host: 'h', path, scheme });
        if (id !== undefined) {
          expect(validSegment(id.owner)).toBe(true);
          expect(validSegment(id.name)).toBe(true);
        }
      }),
    );
  });

  it('scm paths round-trip', () => {
    const seg = fc.stringMatching(/^[A-Za-z0-9._~-]{1,20}$/).filter((s) => s !== '.' && s !== '..');
    fc.assert(
      fc.property(
        seg,
        seg,
        fc.array(
          seg.filter((s) => s.toLowerCase() !== 'scm'),
          { maxLength: 2 },
        ),
        (k, n, ctx) => {
          const id = parseDcRemotePath({
            host: 'h',
            path: [...ctx, 'scm', k, n].join('/'),
            scheme: 'https',
          });
          expect(id).toEqual({ host: 'h', owner: k, name: n });
        },
      ),
    );
  });

  it('repoPath output has exactly the fixed structure whatever the id', () => {
    fc.assert(
      fc.property(fc.string(), fc.string(), (owner, name) => {
        const p = repoPath({ host: 'h', owner, name });
        if (p.ok) expect(p.value).toMatch(/^\/projects\/[^/?#]+\/repos\/[^/?#]+$/);
      }),
    );
  });

  it('queryString round-trips through URLSearchParams', () => {
    fc.assert(
      fc.property(fc.dictionary(fc.stringMatching(/^[a-z.0-9]{1,8}$/), fc.string()), (rec) => {
        const parsed = new URLSearchParams(queryString(rec));
        for (const [k, v] of Object.entries(rec)) expect(parsed.get(k)).toBe(v);
      }),
    );
  });

  it('resolveServerBase is idempotent on its own root', () => {
    fc.assert(
      fc.property(fc.webUrl({ validSchemes: ['http', 'https'] }), (url) => {
        const first = resolveServerBase('h', url);
        if (!first.ok) return;
        const second = resolveServerBase('h', first.value.root);
        expect(second).toEqual(first);
        expect(first.value.root.endsWith('/')).toBe(false);
      }),
    );
  });

  it('stripUserinfo output carries no credentials', () => {
    fc.assert(
      fc.property(
        fc.webUrl({ withQueryParameters: true, validSchemes: ['https', 'ssh'] }),
        fc.stringMatching(/^[a-z]{3,8}$/),
        (url, pw) => {
          const withCreds = url.replace('://', `://u:${pw}@`);
          const out = stripUserinfo(withCreds);
          try {
            const u = new URL(out);
            expect(u.username).toBe('');
            expect(u.password).toBe('');
          } catch {
            // an unparsable URL is returned untouched
          }
        },
      ),
    );
  });

  it('truncate keeps at most max units plus the ellipsis and never splits a pair', () => {
    fc.assert(
      fc.property(fc.string({ unit: 'binary' }), fc.integer({ min: 1, max: 40 }), (s, max) => {
        const t = truncate(s, max);
        expect(t.length).toBeLessThanOrEqual(max + 1);
        const body = t.endsWith('…') && t !== s ? t.slice(0, -1) : t;
        const last = body.charCodeAt(body.length - 1);
        if (t !== s) expect(last >= 0xd800 && last <= 0xdbff).toBe(false);
      }),
    );
  });
});
