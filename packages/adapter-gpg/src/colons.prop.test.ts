import * as fc from 'fast-check';
import { describe, it } from 'vitest';

import { parseColons, unescapeColons } from './colons.js';

describe('parseColons (property)', () => {
  it('never throws on arbitrary text', () => {
    fc.assert(
      fc.property(fc.string({ maxLength: 400 }), (text) => {
        parseColons(text);
      }),
      { numRuns: 300 },
    );
  });

  it('never throws on structured garbage made of record-like lines', () => {
    const field = fc.stringMatching(/^[A-Za-z0-9\\x -]{0,12}$/);
    const line = fc
      .tuple(
        fc.constantFrom('sec', 'ssb', 'fpr', 'uid', 'pub', 'sub', 'grp', 'tru', ''),
        fc.array(field, { maxLength: 20 }),
      )
      .map(([t, f]) => [t, ...f].join(':'));
    fc.assert(
      fc.property(fc.array(line, { maxLength: 30 }), (lines) => {
        const r = parseColons(lines.join('\n'));
        if (r.ok)
          for (const k of r.value) if (k.fingerprint === '') throw new Error('empty fingerprint');
      }),
      { numRuns: 300 },
    );
  });

  it('is invariant under CRLF conversion', () => {
    const rec = fc.constantFrom(
      'sec:u:255:22:0123456789ABCDEF:1700000000:::u:::sc:::+::ed25519:::0:',
      'fpr:::::::::0123456789ABCDEF0123456789ABCDEF01234567:',
      'uid:u::::1::H::Name <n@x.org>::::::::::0:',
      'ssb:u:255:18:FFFF000011112222:1::::::s:::+::cv25519::',
    );
    fc.assert(
      fc.property(fc.array(rec, { maxLength: 12 }), (lines) => {
        const lf = lines.join('\n');
        const crlf = lines.join('\r\n');
        return JSON.stringify(parseColons(lf)) === JSON.stringify(parseColons(crlf));
      }),
      { numRuns: 200 },
    );
  });

  it('unescapeColons round-trips any string escaped like gpg does', () => {
    // Escape every byte >= 0x80 as hex too, so the escaped text is pure ASCII.
    const escapeAll = (s: string): string =>
      Array.from(new TextEncoder().encode(s), (b) =>
        b === 0x3a || b === 0x5c || b < 0x20 || b >= 0x80
          ? `\\x${b.toString(16).padStart(2, '0')}`
          : String.fromCharCode(b),
      ).join('');
    fc.assert(
      fc.property(fc.string({ unit: 'binary', maxLength: 60 }), (s) => {
        const valid = new TextDecoder().decode(new TextEncoder().encode(s));
        return unescapeColons(escapeAll(valid)) === valid;
      }),
      { numRuns: 300 },
    );
  });
});
