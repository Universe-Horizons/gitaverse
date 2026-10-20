import * as fc from 'fast-check';
import { describe, expect, it } from 'vitest';

import { AppError } from './errors.js';
import { REDACTED, redact, secret } from './secret.js';

/** Markers are replaced by a code unit no generated secret contains, so markers cannot hide leaks. */
const SEP = '\u0000';
const unmask = (s: string): string => s.split(REDACTED).join(SEP);
const arbSecretText = fc
  .string({ minLength: 1, maxLength: 24, unit: 'grapheme' })
  .filter((s) => !s.includes(SEP));
const arbText = fc.string({ maxLength: 40, unit: 'binary' });

describe('redact properties', () => {
  // Runs first: later properties register arbitrary secrets that would also mask the host.
  it('never leaks URL userinfo passwords', () => {
    const arbUserinfo = fc.stringMatching(/^[A-Za-z0-9._~%!$&'()*+,;=-]{1,20}$/);
    fc.assert(
      fc.property(arbUserinfo, arbUserinfo, fc.domain(), (user, pass, host) => {
        const marker = `PW${pass}`;
        const out = String(redact(`clone https://${user}:${marker}@${host}/r.git failed`));
        expect(out).not.toContain(marker);
        expect(out).toContain(`https://${REDACTED}@${host}/r.git`);
      }),
    );
  });

  it('never leaks a registered Secret embedded anywhere in a string', () => {
    fc.assert(
      fc.property(arbSecretText, arbText, arbText, fc.nat(3), (value, prefix, suffix, copies) => {
        const s = secret(value);
        const text = prefix + (s + suffix).repeat(copies + 1);
        expect(unmask(String(redact(text)))).not.toContain(s);
      }),
    );
  });

  it('never leaks any of several overlapping Secrets', () => {
    fc.assert(
      fc.property(
        fc.array(arbSecretText, { minLength: 1, maxLength: 5 }),
        fc.array(fc.oneof(arbText, fc.nat(4)), { maxLength: 10 }),
        (values, parts) => {
          const secrets = values.map((v) => secret(v));
          const text = parts
            .map((p) => (typeof p === 'number' ? (secrets[p % secrets.length] ?? '') : p))
            .join('');
          const out = unmask(String(redact(text)));
          for (const s of secrets) expect(out).not.toContain(s);
        },
      ),
    );
  });

  it('never leaks a Secret through AppError.create, nested anywhere', () => {
    fc.assert(
      fc.property(arbSecretText, arbText, (value, noise) => {
        const s = secret(value);
        const e = AppError.create({
          code: 'AuthFailed',
          message: { key: 'k', fallback: noise + s, params: { p: s + noise } },
          details: { stderrTail: `${noise}${s}`, command: ['git', s], nested: { a: [{ b: s }] } },
          cause: new Error(`${s}${noise}`),
        });
        const nested = e.details['nested'] as { a: { b: string }[] };
        const fields = [
          e.message.fallback,
          String(e.message.params?.['p']),
          String(e.details.stderrTail),
          String(e.details.command?.[1]),
          String(nested.a[0]?.b),
          (e.cause as Error).message,
        ];
        for (const f of fields) expect(unmask(f)).not.toContain(s);
      }),
    );
  });
});
