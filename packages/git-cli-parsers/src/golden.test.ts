/**
 * Golden tests (G): every parser against output recorded from real git on fixture scenarios.
 *
 * Normal runs only read `src/<dir>/__golden__/git-<version>/` and need no git. With
 * `GOLDEN_RECORD=1` (`npm run golden:record -- --git <binary>`) the corpus is re-recorded with
 * that git into its own version folder; review the diff before committing.
 */
import * as fc from 'fast-check';
import { afterAll, beforeAll, describe, expect, it } from 'vitest';

import { makeIsolatedGitEnv, type IsolatedGitEnv } from '@git-averse/git-fixtures';

import { goldenCases } from './__fixtures__/golden-corpus.js';
import {
  capsFor,
  goldenFolders,
  readExpected,
  readInputs,
  recording,
  toGoldenJson,
  versionFromFolder,
  writeGolden,
} from './__fixtures__/golden-io.js';
import { recordCase } from './__fixtures__/golden-record.js';

const BASELINE = 'git-2.43.0';

/** Splits `bytes` at the given (sorted, deduplicated) cut points. */
function splitAt(bytes: Uint8Array, cuts: readonly number[]): Uint8Array[] {
  const out: Uint8Array[] = [];
  let start = 0;
  for (const c of cuts) {
    out.push(bytes.subarray(start, c));
    start = c;
  }
  out.push(bytes.subarray(start));
  return out;
}

function oneByteChunks(bytes: Uint8Array): Uint8Array[] {
  const out: Uint8Array[] = [];
  for (let i = 0; i < bytes.length; i++) out.push(bytes.subarray(i, i + 1));
  return out;
}

describe('golden corpus', () => {
  it('has unique case names (they also name the fixture repositories)', () => {
    const names = goldenCases.map((c) => c.name);
    expect(new Set(names).size).toBe(names.length);
  });

  it('covers every parser directory', () => {
    expect(new Set(goldenCases.map((c) => c.dir))).toEqual(
      new Set(['log', 'refs', 'status', 'diff', 'repo', 'objects', 'format']),
    );
  });
});

/** The recording driver; registered only when recording so normal runs report no skipped tests. */
function recordingSuite(): void {
  describe('golden recording (GOLDEN_RECORD=1)', () => {
    let env: IsolatedGitEnv;
    beforeAll(async () => {
      env = await makeIsolatedGitEnv();
    });
    afterAll(async () => {
      await env.dispose();
    });

    for (const c of goldenCases) {
      it(`records ${c.dir}/${c.name}`, async () => {
        const rec = await recordCase(env, c);
        const parsed = c.parse(rec.inputs, rec.caps);
        if (!parsed.ok) throw new Error(`${c.name}: ${JSON.stringify(parsed.error)}`);
        await writeGolden(c.dir, rec.folder, c.name, rec.inputs, parsed.value);
      }, 60_000);
    }
  });
}

function verificationSuite(): void {
  describe('golden verification', () => {
    for (const c of goldenCases) {
      describe(`${c.dir}/${c.name}`, () => {
        const folders = goldenFolders(c.dir).filter(
          (f) => readInputs(c.dir, f, c.name) !== undefined,
        );

        it(`is recorded for the baseline ${BASELINE}`, () => {
          expect(folders).toContain(BASELINE);
        });

        for (const folder of folders) {
          const inputs = readInputs(c.dir, folder, c.name);
          if (inputs === undefined) continue;
          const caps = capsFor(versionFromFolder(folder));
          const expected = readExpected(c.dir, folder, c.name);

          it(`${folder}: parses to the expected records`, () => {
            const r = c.parse(inputs, caps);
            if (!r.ok) throw new Error(JSON.stringify(r.error));
            expect(toGoldenJson(r.value)).toEqual(expected);
          });

          const parseChunks = c.parseChunks;
          if (parseChunks === undefined) continue;
          const bytes = inputs['stdout'] ?? new Uint8Array(0);

          it(`${folder}: 1-byte chunks give the same records`, () => {
            const r = parseChunks(oneByteChunks(bytes), inputs, caps);
            if (!r.ok) throw new Error(JSON.stringify(r.error));
            expect(toGoldenJson(r.value)).toEqual(expected);
          });

          it(`${folder}: any chunking gives the same records`, () => {
            fc.assert(
              fc.property(
                fc.uniqueArray(fc.integer({ min: 0, max: Math.max(0, bytes.length) }), {
                  maxLength: 12,
                }),
                (cuts) => {
                  const sorted = [...cuts].sort((a, b) => a - b);
                  const r = parseChunks(splitAt(bytes, sorted), inputs, caps);
                  expect(r.ok).toBe(true);
                  if (r.ok) expect(toGoldenJson(r.value)).toEqual(expected);
                },
              ),
              { numRuns: 25 },
            );
          });
        }
      });
    }
  });
}

if (recording) recordingSuite();
else verificationSuite();
