/**
 * Golden corpus (ADR-0003 layer G): `--with-colons` output of real gpg 2.4.4 (recorded from a
 * throwaway keyring) and of the gpg 2.2 format (hand-assembled from the 2.2 documentation).
 * `GOLDEN_RECORD=1` rewrites the `.expected.json` files from the parser; review the diff.
 */
import { existsSync, readdirSync, readFileSync, writeFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

import { describe, expect, it } from 'vitest';

import { parseColons } from './colons.js';

const root = join(dirname(fileURLToPath(import.meta.url)), '__golden__');
const recording = process.env['GOLDEN_RECORD'] === '1';

const versions = readdirSync(root).filter((d) => d.startsWith('gpg-'));

describe('parseColons golden corpus', () => {
  it('has corpora for gpg 2.2 and 2.4', () => {
    expect(versions.some((v) => v.startsWith('gpg-2.2'))).toBe(true);
    expect(versions.some((v) => v.startsWith('gpg-2.4'))).toBe(true);
  });

  for (const version of versions) {
    for (const file of readdirSync(join(root, version)).filter((f) => f.endsWith('.input'))) {
      const name = file.slice(0, -'.input'.length);
      it(`${version}/${name}`, () => {
        const input = readFileSync(join(root, version, file), 'utf8');
        const parsed = parseColons(input);
        expect(parsed.ok).toBe(true);
        if (!parsed.ok) return;
        const expectedPath = join(root, version, `${name}.expected.json`);
        if (recording) {
          writeFileSync(expectedPath, `${JSON.stringify(parsed.value, null, 2)}\n`);
        } else if (!existsSync(expectedPath)) {
          throw new Error(
            `golden expectation ${expectedPath} is missing; record it with GOLDEN_RECORD=1`,
          );
        }
        expect(JSON.parse(JSON.stringify(parsed.value))).toEqual(
          JSON.parse(readFileSync(expectedPath, 'utf8')),
        );
        // CRLF line ends (gpg.exe on Windows) parse to the same keys.
        const crlf = parseColons(input.replace(/\n/g, '\r\n'));
        expect(crlf).toEqual(parsed);
      });
    }
  }
});
