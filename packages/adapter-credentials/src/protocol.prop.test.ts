import * as fc from 'fast-check';
import { describe, expect, it } from 'vitest';

import { secret } from '@git-averse/kernel';

import {
  credentialFromUrl,
  encodeCredential,
  parseCredentialOutput,
  validateCredential,
} from './protocol.js';
import type { GitCredential } from './types.js';

const safeText = fc.string({ maxLength: 40 }).filter((s) => !/[\0\r\n]/.test(s));
const unsafeText = fc
  .tuple(
    fc.string({ maxLength: 10 }),
    fc.constantFrom('\n', '\r', '\0', '\r\n'),
    fc.string({ maxLength: 10 }),
  )
  .map(([a, b, c]) => a + b + c);
const hostName = fc.stringMatching(/^[a-z0-9][a-z0-9.-]{0,20}(:\d{1,5})?$/);

const credential = fc.record(
  {
    protocol: fc.constantFrom('https', 'http', 'ssh'),
    host: hostName,
    path: safeText.filter((s) => s !== ''),
    username: safeText.filter((s) => s !== ''),
    password: safeText.filter((s) => s !== '' && s.trim() === s).map((s) => secret(s)),
  },
  { requiredKeys: ['protocol', 'host'] },
);

describe('credential framing (property)', () => {
  it('encode then parse returns the credential', () => {
    fc.assert(
      fc.property(credential, (c: GitCredential) => {
        const withPassword: GitCredential = { ...c, password: c.password ?? secret('x') };
        const parsed = parseCredentialOutput(encodeCredential(withPassword), c);
        expect(parsed).toEqual(withPassword);
      }),
      { numRuns: 300 },
    );
  });

  it('a valid credential encodes to exactly one line per attribute and a blank terminator', () => {
    fc.assert(
      fc.property(credential, (c) => {
        expect(validateCredential(c).ok).toBe(true);
        const text = encodeCredential(c);
        expect(text.endsWith('\n\n')).toBe(true);
        const lines = text.slice(0, -2).split('\n');
        expect(lines.length).toBe(Object.keys(c).length);
        for (const l of lines) expect(l).toMatch(/^[a-z_]+=/);
      }),
      { numRuns: 300 },
    );
  });

  it('a line break or NUL in any free-text field is always refused (injection safety)', () => {
    fc.assert(
      fc.property(
        credential,
        fc.constantFrom('path', 'username', 'password', 'oauthRefreshToken'),
        unsafeText,
        (c, field, bad) => {
          const tainted = { ...c, [field]: secret(bad) } as GitCredential;
          const r = validateCredential(tainted);
          expect(r.ok).toBe(false);
        },
      ),
      { numRuns: 300 },
    );
  });

  it('credentialFromUrl never throws and never yields line breaks', () => {
    fc.assert(
      fc.property(fc.string({ maxLength: 120 }), (url) => {
        const r = credentialFromUrl(url);
        if (r.ok) expect(encodeCredential(r.value)).not.toMatch(/\r|\0/);
      }),
      { numRuns: 500 },
    );
  });

  it('parseCredentialOutput never throws on arbitrary text', () => {
    fc.assert(
      fc.property(fc.string({ maxLength: 300 }), (text) => {
        parseCredentialOutput(text, { protocol: 'https', host: 'h' });
      }),
      { numRuns: 300 },
    );
  });
});
