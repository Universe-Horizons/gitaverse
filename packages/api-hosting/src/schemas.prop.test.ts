/** Property tests of the wire schemas and DTO helpers. */
import * as fc from 'fast-check';
import { describe, expect, it } from 'vitest';

import { hostingDto, redactedText } from './dto.js';
import { hasControl, hostingSchemas } from './schemas.js';

const m = hostingSchemas.methods;
const repoId = 'r-1';

/** A string without control characters or whitespace. */
const tokenChars = fc
  .string({ minLength: 8, maxLength: 200, unit: 'binary' })
  .filter((s) => !hasControl(s) && !/\s/.test(s));

describe('tokens', () => {
  it('accept every printable, whitespace-free text of 8 to 4096 characters', () => {
    fc.assert(
      fc.property(
        tokenChars,
        (token) =>
          m['hosting.account.connect'].params.safeParse({ providerId: 'github', token }).success,
      ),
    );
  });

  it('refuse every text that contains whitespace or a control character', () => {
    fc.assert(
      fc.property(
        tokenChars,
        fc.constantFrom(' ', '\t', '\n', '\r', '\0', '\u001f', '\u007f', ' '),
        fc.nat(),
        (token, bad, at) => {
          const i = at % (token.length + 1);
          const text = `${token.slice(0, i)}${bad}${token.slice(i)}`;
          // U+2028 is whitespace for `\s` but not a control character: both must be refused.
          return !m['hosting.account.connect'].params.safeParse({
            providerId: 'github',
            token: text,
          }).success;
        },
      ),
    );
  });
});

describe('base URLs', () => {
  const label = fc.stringMatching(/^[a-z][a-z0-9-]{0,10}$/);
  const credential = fc.stringMatching(/^[A-Za-z0-9]{1,12}$/);

  it('accept plain http(s) URLs', () => {
    fc.assert(
      fc.property(
        fc.constantFrom('http', 'https'),
        label,
        label,
        fc.option(fc.integer({ min: 1, max: 65535 }), { nil: undefined }),
        (scheme, a, b, port) =>
          m['hosting.account.connect'].params.safeParse({
            providerId: 'github',
            token: 'ghp_abcdefghijklmnop',
            baseUrl: `${scheme}://${a}.${b}${port === undefined ? '' : `:${String(port)}`}/api`,
          }).success,
      ),
    );
  });

  it('refuse every URL with embedded credentials', () => {
    fc.assert(
      fc.property(
        fc.constantFrom('http', 'https'),
        credential,
        fc.option(credential, { nil: undefined }),
        label,
        (scheme, user, pass, h) => {
          const auth = pass === undefined ? user : `${user}:${pass}`;
          return !m['hosting.account.connect'].params.safeParse({
            providerId: 'github',
            token: 'ghp_abcdefghijklmnop',
            baseUrl: `${scheme}://${auth}@${h}.example/api`,
          }).success;
        },
      ),
    );
  });
});

describe('numbers and page sizes', () => {
  it('accept exactly the positive safe integers', () => {
    fc.assert(
      fc.property(
        fc.oneof(
          fc.integer(),
          fc.double({ noNaN: false }),
          fc.constant(Number.MAX_SAFE_INTEGER + 1),
        ),
        (n) => {
          const ok = m['hosting.pull.get'].params.safeParse({ repoId, number: n }).success;
          return ok === (Number.isSafeInteger(n) && n >= 1);
        },
      ),
    );
  });

  it('accept exactly the page sizes 1 to 100', () => {
    fc.assert(
      fc.property(fc.integer({ min: -50, max: 200 }), (perPage) => {
        const ok = m['hosting.repo.list'].params.safeParse({ accountId: 'a', perPage }).success;
        return ok === (perPage >= 1 && perPage <= 100);
      }),
    );
  });
});

describe('free text', () => {
  it('accepts every text without control characters other than tab, CR and LF', () => {
    fc.assert(
      fc.property(
        fc.string({ maxLength: 500, unit: 'binary' }).filter((s) => {
          for (let i = 0; i < s.length; i++) {
            const c = s.charCodeAt(i);
            if ((c < 0x20 && c !== 9 && c !== 10 && c !== 13) || c === 0x7f) return false;
          }
          return true;
        }),
        (body) => m['hosting.issue.create'].params.safeParse({ repoId, title: 't', body }).success,
      ),
    );
  });

  it('single-line fields refuse every control character', () => {
    fc.assert(
      fc.property(
        fc.string({ maxLength: 30 }),
        fc.integer({ min: 0, max: 0x1f }).map((c) => String.fromCharCode(c)),
        fc.string({ maxLength: 30 }),
        (a, ctl, b) =>
          !m['hosting.pull.forBranch'].params.safeParse({ repoId, branch: `x${a}${ctl}${b}` })
            .success,
      ),
    );
  });
});

describe('SSH public keys', () => {
  const keyType = fc.constantFrom(
    'ssh-ed25519',
    'ssh-rsa',
    'ecdsa-sha2-nistp256',
    'sk-ssh-ed25519@openssh.com',
  );
  const b64 = fc.stringMatching(/^[A-Za-z0-9+/]{16,200}={0,2}$/);

  it('accept `type base64 [comment]` on one line', () => {
    fc.assert(
      fc.property(
        keyType,
        b64,
        fc.option(fc.stringMatching(/^[A-Za-z0-9@._ -]{1,40}$/), { nil: undefined }),
        (t, k, c) => {
          const publicKey = c === undefined ? `${t} ${k}` : `${t} ${k} ${c}`;
          return m['hosting.sshKey.upload'].params.safeParse({
            accountId: 'a',
            title: 't',
            publicKey,
          }).success;
        },
      ),
    );
  });

  it('refuse any key with a line break', () => {
    fc.assert(
      fc.property(
        keyType,
        b64,
        fc.constantFrom('\n', '\r\n', '\r'),
        b64,
        (t, k, nl, k2) =>
          !m['hosting.sshKey.upload'].params.safeParse({
            accountId: 'a',
            title: 't',
            publicKey: `${t} ${k}${nl}${t} ${k2}`,
          }).success,
      ),
    );
  });
});

describe('DTO helpers', () => {
  it('diff: a prefix of the input, within the limit, flagged exactly when cut, no lone high surrogate at the cut', () => {
    fc.assert(
      fc.property(
        fc.string({ maxLength: 200, unit: 'binary' }),
        fc.integer({ min: 1, max: 100 }),
        (text, max) => {
          const r = hostingDto.diff(text, max);
          expect(text.startsWith(r.diff)).toBe(true);
          expect(r.diff.length).toBeLessThanOrEqual(max);
          expect(r.truncated).toBe(text.length > max);
          if (!r.truncated) expect(r.diff).toBe(text);
          else {
            const last = r.diff.charCodeAt(r.diff.length - 1);
            const next = text.charCodeAt(r.diff.length);
            // Either the cut is at the limit, or one short to keep a pair whole.
            expect(r.diff.length === max || r.diff.length === max - 1).toBe(true);
            expect(!(last >= 0xd800 && last <= 0xdbff && next >= 0xdc00 && next <= 0xdfff)).toBe(
              true,
            );
          }
        },
      ),
    );
  });

  it('redactedText never leaves URL credentials and is idempotent', () => {
    const word = fc.stringMatching(/^[A-Za-z0-9]{8,16}$/);
    fc.assert(
      fc.property(word, word, fc.stringMatching(/^[a-z]{3,10}$/), (user, pass, host) => {
        const once = redactedText(`https://${user}:${pass}@${host}.example/r.git`);
        expect(once).not.toContain(`${user}:${pass}`);
        expect(redactedText(once)).toBe(once);
      }),
    );
  });
});
