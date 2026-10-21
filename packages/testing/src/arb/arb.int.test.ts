/**
 * Integration: generated values are accepted by real git.
 *
 * - every `arb.unifiedDiff` patch applies with `git apply` and yields the new text;
 * - `cquotePath` quotes exactly as git does (`core.quotePath=true`);
 * - `arb.refName` names are accepted by `git check-ref-format`.
 */
import { readFile, rm } from 'node:fs/promises';
import { join } from 'node:path';

import * as fc from 'fast-check';
import { afterAll, beforeAll, describe, expect, it } from 'vitest';

import {
  RepoFixture,
  isOs,
  makeIsolatedGitEnv,
  type IsolatedGitEnv,
  type Repo,
} from '@git-averse/git-fixtures';

import { arb, cquotePath } from './index.js';

let env: IsolatedGitEnv;
let repo: Repo;

beforeAll(async () => {
  env = await makeIsolatedGitEnv();
  repo = await RepoFixture.in(env)
    .commit('init', { files: { '.keep': '' } })
    .build();
});

afterAll(async () => {
  await repo.dispose();
  await env.dispose();
});

describe('arbitraries against real git', () => {
  it('arb.unifiedDiff patches apply with `git apply` and produce the new text', async () => {
    await fc.assert(
      fc.asyncProperty(arb.unifiedDiff({ maxLines: 12 }), async (d) => {
        const file = join(repo.path, d.path);
        await rm(join(repo.path, d.path.split('/')[0] ?? d.path), { recursive: true, force: true });
        if (d.oldText !== '') await repo.writeFile(d.path, d.oldText);
        const check = await repo.git(['apply', '--check', '--whitespace=nowarn', '-'], {
          stdin: d.text,
          expectFail: true,
        });
        expect(check.stderr, d.text).toBe('');
        expect(check.code).toBe(0);
        await repo.git(['apply', '--whitespace=nowarn', '-'], { stdin: d.text });
        if (d.newText === '') {
          await expect(readFile(file)).rejects.toThrow();
        } else {
          expect(new TextDecoder().decode(await readFile(file))).toBe(d.newText);
        }
        // Reversing the patch restores the old text.
        await repo.git(['apply', '-R', '--whitespace=nowarn', '-'], { stdin: d.text });
        if (d.oldText !== '') {
          expect(new TextDecoder().decode(await readFile(file))).toBe(d.oldText);
        }
      }),
      { numRuns: 40 },
    );
  });

  it.skipIf(isOs('win32'))('cquotePath quotes exactly like git ls-files', async () => {
    const names = [
      'plain.txt',
      'with space.txt',
      'tab\there.txt',
      'new\nline.txt',
      'quote"d.txt',
      'back\\slash.txt',
      'café.txt',
      '日本.txt',
      'emoji-😀.txt',
      'ctrl\u0001.txt',
      'del\u007f.txt',
    ];
    const r = await RepoFixture.in(env)
      .commit('a', { files: Object.fromEntries(names.map((n) => [n, n])) })
      .build();
    try {
      const out = new TextDecoder().decode(
        (await r.git(['-c', 'core.quotepath=true', 'ls-files'])).stdout,
      );
      const listed = out.split('\n').filter((l) => l !== '');
      expect(listed.slice().sort()).toEqual(names.map((n) => cquotePath(n)).sort());
    } finally {
      await r.dispose();
    }
  });

  it('arb.refName names pass `git check-ref-format`', async () => {
    await fc.assert(
      fc.asyncProperty(arb.refName, async (name) => {
        const res = await repo.git(['check-ref-format', name], { expectFail: true });
        expect(res.code, name).toBe(0);
      }),
      { numRuns: 60 },
    );
  });
});
