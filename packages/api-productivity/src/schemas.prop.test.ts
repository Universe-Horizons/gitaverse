/** Property tests of the wire schemas and byte helpers. */
import * as fc from 'fast-check';
import { describe, expect, it } from 'vitest';

import { fromBytes, toBytes } from './dto.js';
import { hasControl, maxTerminalWriteBytes, productivitySchemas } from './schemas.js';

const m = productivitySchemas.methods;
const repoId = 'r-1';

const badChar = fc.constantFrom('\0', '\n', '\r', '\t', '\x01', '\x1f', '\x7f');

describe('revision and path schemas', () => {
  it('accept every control-free revision that does not start with a dash', () => {
    fc.assert(
      fc.property(
        fc
          .string({ minLength: 1, maxLength: 1024, unit: 'binary' })
          .filter((s) => !hasControl(s) && !s.startsWith('-')),
        (rev) => m['blame.file'].params.safeParse({ repoId, rev, path: 'a' }).success,
      ),
    );
  });

  it('refuse every revision with a leading dash or a control character', () => {
    fc.assert(
      fc.property(
        fc.string({ maxLength: 40 }),
        badChar,
        fc.string({ maxLength: 40 }),
        fc.boolean(),
        (a, bad, b, leading) => {
          const rev = leading ? `-${a}${b}` : `${a}${bad}${b}`;
          return !m['blame.file'].params.safeParse({ repoId, rev, path: 'a' }).success;
        },
      ),
    );
  });

  it('refuse a control character in any path-carrying method', () => {
    fc.assert(
      fc.property(
        fc.string({ maxLength: 20 }),
        badChar,
        fc.string({ maxLength: 20 }),
        (a, bad, b) => {
          const path = `${a}${bad}${b}`;
          return (
            !m['files.read'].params.safeParse({ repoId, path }).success &&
            !m['files.version'].params.safeParse({ repoId, path }).success &&
            !m['blame.file'].params.safeParse({ repoId, rev: 'HEAD', path }).success &&
            !m['workspaces.syncFolder'].params.safeParse({ path }).success
          );
        },
      ),
    );
  });

  it('accept control-free paths of any script', () => {
    fc.assert(
      fc.property(
        fc.string({ minLength: 1, maxLength: 200, unit: 'binary' }).filter((s) => !hasControl(s)),
        (path) => m['files.read'].params.safeParse({ repoId, path }).success,
      ),
    );
  });
});

describe('settings values', () => {
  it('accept any JSON value (the service validates it against the key)', () => {
    fc.assert(
      fc.property(
        fc.jsonValue(),
        (value) => m['settings.set'].params.safeParse({ key: 'ui.theme', value }).success,
      ),
    );
  });
});

describe('terminal input', () => {
  it('accepts any text and any byte string within the bound', () => {
    fc.assert(
      fc.property(
        fc.string({ maxLength: 500, unit: 'binary' }),
        fc.uint8Array({ maxLength: 500 }),
        (s, b) => {
          const t = (data: unknown) =>
            m['terminal.write'].params.safeParse({ id: 't', data }).success;
          return t(s) && t(b);
        },
      ),
    );
  });

  it('refuses byte strings above the bound', () => {
    expect(
      m['terminal.write'].params.safeParse({
        id: 't',
        data: new Uint8Array(maxTerminalWriteBytes + 1),
      }).success,
    ).toBe(false);
  });
});

describe('byte helpers', () => {
  it('round-trip every well-formed string', () => {
    fc.assert(
      fc.property(fc.string({ unit: 'grapheme', maxLength: 300 }), (s) => {
        expect(fromBytes(toBytes(s))).toBe(s);
      }),
    );
  });

  it('never throw on any string, lone surrogates included, and yield valid UTF-8', () => {
    fc.assert(
      fc.property(fc.string({ unit: 'binary', maxLength: 300 }), (s) => {
        const bytes = toBytes(s);
        const back = fromBytes(bytes);
        // A second round trip is stable: lone surrogates became U+FFFD the first time.
        expect(fromBytes(toBytes(back))).toBe(back);
      }),
    );
  });

  it('decoding arbitrary bytes never throws', () => {
    fc.assert(
      fc.property(fc.uint8Array({ maxLength: 300 }), (b) => {
        expect(typeof fromBytes(b)).toBe('string');
      }),
    );
  });
});
