import * as fc from 'fast-check';
import { describe, expect, it } from 'vitest';

import { addSigner, parseAllowedSigners, removeSigner } from './allowed-signers.js';

const principal = fc
  .stringMatching(/^[a-z0-9._*-]{1,12}@[a-z0-9.-]{1,12}$/)
  .filter((p) => !p.includes(' '));
const keyBlob = fc.stringMatching(/^[A-Za-z0-9+/]{16,64}$/);
const comment = fc.stringMatching(/^[a-z0-9 ]{0,12}$/).map((s) => s.trim());
const filler = fc.array(
  fc.oneof(
    fc.constant(''),
    fc.stringMatching(/^# [a-z ]{0,20}$/),
    fc.stringMatching(/^[a-z ]{1,20}$/).filter((s) => !s.includes('ssh-')),
  ),
  { maxLength: 8 },
);
const eol = fc.constantFrom('\n', '\r\n');

describe('allowed signers (properties)', () => {
  it('add then parse finds the entry; add twice changes nothing more', () => {
    fc.assert(
      fc.property(filler, eol, principal, keyBlob, comment, (lines, nl, p, k, c) => {
        const base = lines.join(nl);
        const once = addSigner(base, p, { type: 'ssh-ed25519', key: k, comment: c });
        const found = parseAllowedSigners(once.text).filter(
          (s) => s.principals.includes(p) && s.key === k,
        );
        expect(found).toHaveLength(1);
        const twice = addSigner(once.text, p, { type: 'ssh-ed25519', key: k, comment: c });
        expect(twice.added).toBe(false);
        expect(twice.text).toBe(once.text);
        // everything that was there is still there, in order
        expect(once.text.startsWith(base)).toBe(true);
      }),
    );
  });

  it('remove after add restores the original entries and keeps non-entry lines', () => {
    fc.assert(
      fc.property(filler, principal, keyBlob, (lines, p, k) => {
        const base = lines.join('\n') + (lines.length > 0 ? '\n' : '');
        const added = addSigner(base, p, { type: 'ssh-ed25519', key: k, comment: '' });
        const removed = removeSigner(added.text, p);
        expect(removed.removed).toBe(1);
        expect(removed.text).toBe(base);
      }),
    );
  });

  it('removing an absent principal is the identity', () => {
    fc.assert(
      fc.property(filler, eol, (lines, nl) => {
        const text = lines.join(nl);
        expect(removeSigner(text, 'absent@nowhere.invalid')).toEqual({ text, removed: 0 });
      }),
    );
  });
});
