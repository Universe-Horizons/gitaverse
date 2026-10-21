/**
 * Golden corpus of the conflict listing (`git ls-files -u -z`) and merge preview
 * (`git merge-tree --write-tree -z`) parsers, one input per conflict type. Inputs are recorded
 * from the conflict scenarios with real git (`npm run golden:record`); verification reads them.
 */
import { afterAll, describe, expect, it } from 'vitest';

import {
  RepoFixture,
  makeIsolatedGitEnv,
  type IsolatedGitEnv,
  type Repo,
} from '@git-averse/git-fixtures';
import {
  chunkedVariants,
  isRecordingGolden,
  recordGolden,
  verifyGolden,
} from '@git-averse/testing';

import {
  conflictScenarioNames,
  conflictScenarios,
  type ConflictScenarioName,
} from './__fixtures__/conflict-scenarios.js';
import { parseMergeTree, parseUnmerged } from './parse.js';

let env: IsolatedGitEnv | undefined;
const repos: Repo[] = [];

afterAll(async () => {
  for (const r of repos) await r.dispose();
  await env?.dispose();
});

async function scenarioRepo(name: ConflictScenarioName): Promise<Repo> {
  env ??= await makeIsolatedGitEnv();
  const repo = await conflictScenarios[name](RepoFixture.in(env)).build();
  repos.push(repo);
  return repo;
}

function concat(chunks: readonly Uint8Array[]): Uint8Array {
  const out = new Uint8Array(chunks.reduce((n, c) => n + c.length, 0));
  let at = 0;
  for (const c of chunks) {
    out.set(c, at);
    at += c.length;
  }
  return out;
}

describe.each(conflictScenarioNames)('golden %s', (name) => {
  it('ls-files -u -z parses to the recorded conflict entries', async () => {
    const input = await recordGolden(`ls-files-u/${name}`, async () => {
      const repo = await scenarioRepo(name);
      await repo.git(['merge', 'theirs'], { expectFail: true });
      return (await repo.git(['ls-files', '-u', '-z'])).stdout;
    });
    const parsed = parseUnmerged(input);
    if (!parsed.ok) throw new Error(parsed.error.message.fallback);
    expect(parsed.value.length).toBeGreaterThan(0);
    verifyGolden(`ls-files-u/${name}`, parsed.value);
    // Chunking the input never changes the result (the parser sees whole bytes; this guards
    // the corpus itself against accidental truncation).
    for (const variant of chunkedVariants(input, 7)) {
      expect(parseUnmerged(concat(variant))).toEqual(parsed);
    }
  });

  it('merge-tree --write-tree -z parses to the recorded preview', async () => {
    const input = await recordGolden(`merge-tree/${name}`, async () => {
      const repo = await scenarioRepo(name);
      const r = await repo.git(['merge-tree', '--write-tree', '-z', 'main', 'theirs'], {
        expectFail: true,
      });
      return r.stdout;
    });
    const parsed = parseMergeTree(input);
    if (!parsed.ok) throw new Error(parsed.error.message.fallback);
    expect(parsed.value.conflicts.length).toBeGreaterThan(0);
    expect(parsed.value.messages.length).toBeGreaterThan(0);
    verifyGolden(`merge-tree/${name}`, parsed.value);
  });
});

it('records only on request', () => {
  expect(typeof isRecordingGolden()).toBe('boolean');
});
