import { describe, expect, it } from 'vitest';

import { secret } from '@git-averse/kernel';

import { homeScrubber, redactString, sanitize, truncate } from './sanitize.js';

describe('homeScrubber', () => {
  it('replaces the home directory on path boundaries only', () => {
    const f = homeScrubber('/home/ana');
    expect(f('/home/ana/repo and /home/ana')).toBe('~/repo and ~');
    expect(f('/home/anabel/repo')).toBe('/home/anabel/repo');
    expect(f('cwd="/home/ana"')).toBe('cwd="~"');
  });
  it('handles Windows spellings, case-insensitively, with trailing separators', () => {
    const f = homeScrubber('C:\\Users\\Ana\\');
    expect(f('C:\\Users\\Ana\\repo')).toBe('~\\repo');
    expect(f('c:/users/ana/repo')).toBe('~/repo');
  });
  it('is the identity without a home or with a trivial one', () => {
    expect(homeScrubber(undefined)('/a/b')).toBe('/a/b');
    expect(homeScrubber('/')('/a/b')).toBe('/a/b');
    expect(homeScrubber('')('/a/b')).toBe('/a/b');
  });
  it('escapes regular-expression characters in the home path', () => {
    const f = homeScrubber('/home/a.b+(c)');
    expect(f('/home/a.b+(c)/x /home/aXb+(c)/x')).toBe('~/x /home/aXb+(c)/x');
  });
});

describe('truncate', () => {
  it('leaves short strings and cuts long ones noting the loss', () => {
    expect(truncate('abc', 5)).toBe('abc');
    expect(truncate('abcdef', 3)).toBe('abc… [+3 chars]');
  });
  it('never splits a surrogate pair', () => {
    const s = `a${'😀'.repeat(3)}`; // 1 + 6 units
    const out = truncate(s, 2);
    expect(out.startsWith('a… [+')).toBe(true);
    expect(() => encodeURIComponent(out)).not.toThrow();
  });
});

describe('sanitize', () => {
  it('normalises -0 so the output round-trips through JSON', () => {
    expect(Object.is(sanitize(-0), 0)).toBe(true);
    expect(Object.is((sanitize({ n: -0 }) as { n: number }).n, 0)).toBe(true);
  });
  it('passes plain JSON through unchanged', () => {
    const v = { a: 1, b: ['x', true, null], c: { d: 'é😀' } };
    expect(sanitize(v)).toEqual(v);
  });
  it('redacts secrets by key, by brand and inside text', () => {
    const out = JSON.stringify(
      sanitize({
        token: 'ghp_abcdefghijklmnopqrstuvwxyz0123456789',
        password: 'hunter2hunter2',
        nested: { authorization: 'Bearer abcdefghijklmnop' },
        branded: secret('very-secret-value'),
        url: 'fetch https://bob:s3cr3tpass@example.com/r.git failed',
      }),
    );
    for (const leak of ['ghp_abcdef', 'hunter2', 'abcdefghijklmnop', 'very-secret', 's3cr3tpass']) {
      expect(out).not.toContain(leak);
    }
  });
  it('scrubs the home directory in values and keys', () => {
    const out = sanitize({ path: '/home/ana/repo', '/home/ana/k': 1 }, { home: '/home/ana' });
    expect(out).toEqual({ path: '~/repo', '~/k': 1 });
  });
  it('bounds strings, arrays, keys and depth', () => {
    const out = sanitize(
      {
        s: 'x'.repeat(50),
        a: [1, 2, 3, 4, 5],
        o: { k1: 1, k2: 2, k3: 3 },
        deep: { a: { b: { c: 1 } } },
      },
      { limits: { maxString: 10, maxArray: 2, maxKeys: 2, maxDepth: 3 } },
    ) as Record<string, unknown>;
    const deep = sanitize({ a: { b: { c: 1 } } }, { limits: { maxDepth: 2 } });
    expect(out['s']).toBe(`${'x'.repeat(10)}… [+40 chars]`);
    expect(out['a']).toEqual([1, 2, '[+3 more]']);
    expect(Object.keys(out)).toHaveLength(3); // two keys and the marker
    expect(JSON.stringify(deep)).toContain('too deep');
  });
  it('handles cycles, shared references, and a __proto__ key', () => {
    const a: Record<string, unknown> = { name: 'a' };
    a['self'] = a;
    expect(sanitize(a)).toEqual({ name: 'a', self: '[Circular]' });
    const shared = { x: 1 };
    expect(sanitize({ p: shared, q: shared })).toEqual({ p: { x: 1 }, q: { x: 1 } });
    const evil = JSON.parse('{"__proto__": {"polluted": true}}') as unknown;
    const out = sanitize(evil) as Record<string, unknown>;
    expect(({} as Record<string, unknown>)['polluted']).toBeUndefined();
    expect(Object.getPrototypeOf(out)).toBe(Object.prototype);
    expect(Object.keys(out).every((k) => k === '__proto__')).toBe(true);
  });
  it('bounds the total work on a wide shared-reference graph', () => {
    const leaf = { v: 1 };
    const layer = (child: unknown) => Array.from({ length: 50 }, () => child);
    let g: unknown = leaf;
    for (let i = 0; i < 6; i++) g = layer(g);
    const t0 = Date.now();
    const out = JSON.stringify(sanitize(g, { limits: { maxDepth: 10 } }));
    expect(Date.now() - t0).toBeLessThan(2000);
    expect(out).toContain('too large');
  });
  it('represents errors, bytes, dates, bigint, non-finite numbers and functions', () => {
    const out = sanitize(
      {
        e: new Error('bad thing at /home/ana/x'),
        b: new Uint8Array(5),
        d: new Date(0),
        bad: new Date(NaN),
        n: 10n,
        nan: NaN,
        inf: Infinity,
        f: () => 1,
        u: undefined,
        s: Symbol('x'),
      },
      { home: '/home/ana' },
    );
    expect(out).toEqual({
      e: { name: 'Error', message: 'bad thing at ~/x' },
      b: '[5 bytes]',
      d: '1970-01-01T00:00:00.000Z',
      bad: null,
      n: '10',
      nan: 'NaN',
      inf: 'Infinity',
      f: null,
      u: null,
      s: null,
    });
  });
  it('never throws on hostile getters or proxies', () => {
    const hostile = {
      get boom(): string {
        throw new Error('getter');
      },
    };
    expect(() => sanitize(hostile)).not.toThrow();
    const proxy = new Proxy(
      {},
      {
        ownKeys: () => {
          throw new Error('trap');
        },
      },
    );
    expect(() => sanitize(proxy)).not.toThrow();
    expect(typeof sanitize(proxy)).toBe('string');
  });
  it('keeps unicode and CRLF text intact', () => {
    expect(sanitize('línea1\r\nlínea2 😀')).toBe('línea1\r\nlínea2 😀');
  });
  it('redacts well-known token formats and assignments in free text', () => {
    const text = [
      'using ghp_0123456789abcdefghijklmnopqrstuvwxyz now',
      'glpat-abcdefghijklmnopqrst',
      'password=hunter2 and token: "abc def" and API_KEY = zzz',
      'AKIAABCDEFGHIJKLMNOP',
      'eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.abcdefghijk',
    ].join('\n');
    const out = redactString(text);
    for (const leak of [
      'ghp_0123',
      'glpat-abc',
      'hunter2',
      'abc def',
      'zzz',
      'AKIAABC',
      'eyJhbGci',
    ]) {
      expect(out).not.toContain(leak);
    }
    expect(out).toContain('password=[REDACTED]');
    expect(out).toContain('using [REDACTED] now');
  });
  it('does not mangle ordinary words that merely contain a keyword', () => {
    expect(redactString('secretary tokenizer passwords-policy')).toBe(
      'secretary tokenizer passwords-policy',
    );
  });
  it('redactString redacts bearer tokens', () => {
    expect(redactString('Authorization: Bearer abcdefghijklmnopqrstuv')).not.toContain(
      'abcdefghijklmnopqrstuv',
    );
  });
});
