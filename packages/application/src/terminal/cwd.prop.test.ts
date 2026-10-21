import * as fc from 'fast-check';
import { describe, expect, it } from 'vitest';

import { CwdTracker } from './cwd.js';

describe('CwdTracker properties', () => {
  it('finds the last report however the output is chunked', () => {
    const segment = fc.stringMatching(/^[a-z0-9]{1,8}$/);
    fc.assert(
      fc.property(
        fc.array(segment, { minLength: 1, maxLength: 4 }),
        fc.array(fc.string({ maxLength: 12 }), { maxLength: 4 }),
        fc.array(fc.integer({ min: 1, max: 15 }), { minLength: 1, maxLength: 12 }),
        (dirs, noise, cuts) => {
          const parts: string[] = [];
          dirs.forEach((d, i) => {
            parts.push(noise[i] ?? '', `\x1b]7;file://h/${d}\x07`);
          });
          // eslint-disable-next-line no-control-regex
          const text = parts.join('').replace(/\x1b(?!]7;)/g, '');
          const expected = `/${dirs[dirs.length - 1] ?? ''}`;
          const t = new CwdTracker();
          let at = 0;
          let last: string | undefined;
          let i = 0;
          while (at < text.length) {
            const n = cuts[i++ % cuts.length] ?? 1;
            const r = t.feed(text.slice(at, at + n));
            if (r !== undefined) last = r;
            at += n;
          }
          expect(last).toBe(expected);
        },
      ),
    );
  });

  it('never throws on arbitrary output', () => {
    fc.assert(
      fc.property(fc.array(fc.string({ unit: 'binary' }), { maxLength: 10 }), (chunks) => {
        const t = new CwdTracker();
        for (const c of chunks) t.feed(c);
      }),
    );
  });
});
