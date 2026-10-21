/**
 * Integration (I): the golden recording driver against the git under test. Every corpus case
 * builds its fixture scenario, runs the real git command (FormatSpec formats included) and
 * parses the output. When a corpus folder exists for this git version the parsed output must
 * equal its expected JSON; otherwise (a git version without a recorded corpus yet) the output
 * must still parse, chunk-invariantly.
 */
import { afterAll, beforeAll, describe, expect, it } from 'vitest';

import { makeIsolatedGitEnv, type IsolatedGitEnv } from '@git-averse/git-fixtures';

import { goldenCases } from './__fixtures__/golden-corpus.js';
import { readExpected, readInputs, toGoldenJson } from './__fixtures__/golden-io.js';
import { recordCase } from './__fixtures__/golden-record.js';

let env: IsolatedGitEnv;

beforeAll(async () => {
  env = await makeIsolatedGitEnv();
});

afterAll(async () => {
  await env.dispose();
});

describe('golden recording driver (real git)', () => {
  for (const c of goldenCases) {
    it(`${c.dir}/${c.name} parses the output of the git under test`, async () => {
      const rec = await recordCase(env, c);
      const parsed = c.parse(rec.inputs, rec.caps);
      if (!parsed.ok) throw new Error(JSON.stringify(parsed.error));

      const parseChunks = c.parseChunks;
      if (parseChunks !== undefined) {
        const bytes = rec.inputs['stdout'] ?? new Uint8Array(0);
        const chunks: Uint8Array[] = [];
        for (let i = 0; i < bytes.length; i += 7) chunks.push(bytes.subarray(i, i + 7));
        const again = parseChunks(chunks, rec.inputs, rec.caps);
        expect(again.ok && toGoldenJson(again.value)).toEqual(toGoldenJson(parsed.value));
      }

      if (readInputs(c.dir, rec.folder, c.name) !== undefined) {
        expect(toGoldenJson(parsed.value)).toEqual(readExpected(c.dir, rec.folder, c.name));
      }
    });
  }
});
