import * as fc from 'fast-check';
import { describe, expect, it } from 'vitest';

import { parseRemoteUrl } from './remote-url.js';

const segment = fc.stringMatching(/^[A-Za-z0-9][A-Za-z0-9_-]{0,15}$/);
const host = fc.stringMatching(/^[a-z][a-z0-9-]{0,10}(\.[a-z]{2,5}){1,2}$/);

describe('parseRemoteUrl properties', () => {
  it('every URL form of one repository parses to the same host name and path', () => {
    fc.assert(
      fc.property(
        host,
        fc.array(segment, { minLength: 2, maxLength: 4 }),
        fc.boolean(),
        (h, segs, dotGit) => {
          const path = segs.join('/');
          const suffix = dotGit ? '.git' : '';
          const forms = [
            `https://${h}/${path}${suffix}`,
            `https://user:fake-pw@${h}/${path}${suffix}/`,
            `ssh://git@${h}/${path}${suffix}`,
            `git@${h}:${path}${suffix}`,
            `git://${h}/${path}${suffix}`,
          ];
          for (const f of forms) {
            const p = parseRemoteUrl(f);
            expect(p?.host).toBe(h);
            expect(p?.path).toBe(path);
          }
        },
      ),
    );
  });

  it('never throws and never returns userinfo, for arbitrary input', () => {
    fc.assert(
      fc.property(
        fc.string({ maxLength: 200 }),
        fc.string({ unit: 'binary', maxLength: 50 }),
        (a, b) => {
          for (const s of [a, b, `https://${a}`, `${a}@${b}:x/y`]) {
            const p = parseRemoteUrl(s);
            if (p !== undefined) {
              expect(p.host).not.toContain('@');
              expect(p.path.length).toBeGreaterThan(0);
              expect(p.path.startsWith('/')).toBe(false);
              expect(p.path.split('/')).not.toContain('..');
            }
          }
        },
      ),
    );
  });
});
