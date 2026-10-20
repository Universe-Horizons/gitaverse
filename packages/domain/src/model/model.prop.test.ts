import * as fc from 'fast-check';
import { describe, expect, it } from 'vitest';

import { hasControlChar } from './errors.js';

import {
  formatIdentity,
  formatTrailers,
  joinRepoPath,
  oidFromBytes,
  oidToBytes,
  parseIdentity,
  parseOid,
  parseRefName,
  parseRepoPath,
  parseRepoRelativePath,
  parseRevspec,
  parseTrailers,
  refKind,
  shortRef,
  type Trailer,
} from './index.js';

const arbHex = (n: number): fc.Arbitrary<string> =>
  fc.stringMatching(new RegExp(`^[0-9a-f]{${n}}$`));
const arbOidText = fc.oneof(arbHex(40), arbHex(64));

const arbSegment = fc
  .string({ minLength: 1, maxLength: 8, unit: 'grapheme' })
  .filter((s) => !s.includes('/') && !s.includes('\0'));
const arbMessyPath = fc
  .array(fc.oneof(arbSegment, fc.constant('.'), fc.constant(''), fc.constant('..')), {
    maxLength: 8,
  })
  .map((parts) => parts.join('/'));

describe('oid properties', () => {
  it('bytes round-trip', () => {
    fc.assert(
      fc.property(arbOidText, (s) => {
        const r = parseOid(s);
        expect(r.ok).toBe(true);
        if (!r.ok) return;
        expect(oidFromBytes(oidToBytes(r.value))).toEqual({ ok: true, value: s });
      }),
    );
  });

  it('parseOid accepts exactly the 40/64 hex strings', () => {
    fc.assert(
      fc.property(fc.string({ maxLength: 70, unit: 'binary' }), (s) => {
        expect(parseOid(s).ok).toBe(/^([0-9a-fA-F]{40}|[0-9a-fA-F]{64})$/.test(s));
      }),
      { numRuns: 500 },
    );
  });
});

describe('path properties', () => {
  it('parseRepoRelativePath is idempotent', () => {
    fc.assert(
      fc.property(arbMessyPath, fc.boolean(), fc.boolean(), (s, windows, nfc) => {
        const o = { windows, nfc };
        const first = parseRepoRelativePath(s, o);
        if (!first.ok) return;
        expect(parseRepoRelativePath(first.value, o)).toEqual(first);
      }),
      { numRuns: 500 },
    );
  });

  it('accepted results never start with / and have no . or .. segments or doubled slashes', () => {
    fc.assert(
      fc.property(fc.string({ maxLength: 30, unit: 'binary' }), fc.boolean(), (s, windows) => {
        const r = parseRepoRelativePath(s, { windows });
        if (!r.ok) return;
        expect(r.value.startsWith('/')).toBe(false);
        expect(r.value.endsWith('/')).toBe(false);
        expect(r.value).not.toContain('//');
        expect(r.value.split('/').some((x) => x === '.' || x === '..' || x === '')).toBe(false);
        if (windows) expect(r.value).not.toContain('\\');
      }),
      { numRuns: 500 },
    );
  });

  it('joinRepoPath keeps the base prefix and never doubles separators', () => {
    fc.assert(
      fc.property(
        fc.constantFrom('/', '/r', '/r/', 'C:\\r', 'C:\\r\\', '\\\\s\\h\\r'),
        arbSegment.filter((s) => s !== '.' && s !== '..' && !s.includes('\\')),
        (base, seg) => {
          const bp = parseRepoPath(base);
          const rp = parseRepoRelativePath(seg);
          if (!bp.ok || !rp.ok) return;
          const out = joinRepoPath(bp.value, rp.value);
          expect(out.endsWith(rp.value.replaceAll('/', base.includes('\\') ? '\\' : '/'))).toBe(
            true,
          );
          expect(parseRepoPath(out).ok).toBe(true);
          expect(out.replace(/^\\\\/, '')).not.toMatch(/[\\/]{2}/);
        },
      ),
    );
  });
});

describe('ref name properties', () => {
  it('accepted names satisfy the documented rules', () => {
    fc.assert(
      fc.property(fc.string({ maxLength: 24, unit: 'binary' }), (tail) => {
        const r = parseRefName(`refs/heads/${tail}`);
        if (!r.ok) return;
        const s = r.value;
        expect(s).not.toMatch(/\.\.|@\{|[\s~^:?*[\\]|\/\/|\.$|\/$/);
        expect(
          s.split('/').every((c) => c !== '' && !c.startsWith('.') && !c.endsWith('.lock')),
        ).toBe(true);
        expect(hasControlChar(s)).toBe(false);
      }),
      { numRuns: 1000 },
    );
  });

  it('shortRef/refKind are total over valid names and shortRef never grows the name', () => {
    fc.assert(
      fc.property(
        fc.constantFrom('heads', 'tags', 'remotes', 'notes', 'x'),
        arbSegment,
        (ns, seg) => {
          const r = parseRefName(`refs/${ns}/${seg}`);
          if (!r.ok) return;
          expect(shortRef(r.value).length).toBeLessThanOrEqual(r.value.length);
          expect(typeof refKind(r.value)).toBe('string');
        },
      ),
    );
  });
});

describe('revspec properties', () => {
  it('accepted revspecs have no leading dash and no control characters', () => {
    fc.assert(
      fc.property(fc.string({ maxLength: 30, unit: 'binary' }), (s) => {
        const r = parseRevspec(s);
        expect(r.ok).toBe(s.length > 0 && !s.startsWith('-') && !hasControlChar(s));
      }),
      { numRuns: 500 },
    );
  });
});

describe('identity properties', () => {
  it('parse(format(i)) equals the cleaned identity', () => {
    const arbPart = fc.string({ maxLength: 20, unit: 'grapheme' });
    fc.assert(
      fc.property(arbPart, arbPart, (name, email) => {
        const formatted = formatIdentity({ name, email });
        const parsed = parseIdentity(formatted);
        expect(parsed.ok).toBe(true);
        if (!parsed.ok) return;
        const clean = (x: string): string => x.replace(/[<>\n\r\0]/g, '').trim();
        expect(parsed.value).toEqual({ name: clean(name), email: clean(email) });
        expect(formatIdentity(parsed.value)).toBe(formatted);
      }),
      { numRuns: 500 },
    );
  });
});

describe('trailer properties', () => {
  const arbToken = fc.stringMatching(/^[A-Za-z0-9][A-Za-z0-9-]{0,10}$/);
  const arbLine = fc.stringMatching(/^[^\s\n\r][^\n\r]{0,20}$/).map((s) => s.trimEnd());
  const arbValue = fc
    .tuple(arbLine, fc.array(fc.tuple(fc.constantFrom(' ', '  ', '\t'), arbLine), { maxLength: 2 }))
    .map(([first, rest]) => [first, ...rest.map(([ws, t]) => `${ws}${t}`)].join('\n'));
  const arbTrailer: fc.Arbitrary<Trailer> = fc.record({ token: arbToken, value: arbValue });
  const arbTrailers = fc.array(arbTrailer, { minLength: 1, maxLength: 5 });
  const arbProse = fc.stringMatching(/^[A-Za-z][A-Za-z .,]{0,30}$/);

  it('parse recovers what format wrote after a prose paragraph', () => {
    fc.assert(
      fc.property(arbProse, arbTrailers, (prose, trailers) => {
        const body = `${prose}\n\n${formatTrailers(trailers)}\n`;
        const parsed = parseTrailers(body);
        expect(parsed.trailers).toEqual(trailers);
        expect(parsed.bodyWithoutTrailers).toBe(prose);
      }),
      { numRuns: 500 },
    );
  });

  it('format(parse(block)) is the identity on canonical blocks', () => {
    fc.assert(
      fc.property(arbTrailers, (trailers) => {
        const block = formatTrailers(trailers);
        expect(formatTrailers(parseTrailers(block).trailers)).toBe(block);
      }),
      { numRuns: 500 },
    );
  });

  it('parse(format(ts)).trailers equals ts and bodyWithoutTrailers is empty when the body is only trailers', () => {
    fc.assert(
      fc.property(arbTrailers, (ts) => {
        const r = parseTrailers(formatTrailers(ts));
        expect(r.trailers).toEqual(ts);
        expect(r.bodyWithoutTrailers).toBe('');
      }),
    );
  });

  it('never throws, bodyWithoutTrailers is a prefix of the body, and nothing is lost when nothing parses', () => {
    fc.assert(
      fc.property(fc.string({ maxLength: 80, unit: 'binary' }), (body) => {
        const r = parseTrailers(body);
        expect(body.startsWith(r.bodyWithoutTrailers)).toBe(true);
        if (r.trailers.length === 0) expect(r.bodyWithoutTrailers).toBe(body);
      }),
      { numRuns: 500 },
    );
  });
});
