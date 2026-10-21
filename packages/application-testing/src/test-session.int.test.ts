/**
 * createTestSession over a real fixture repository without a model or engine: the repository
 * is snapshotted (with file contents) into an in-memory model whose derived state matches git.
 */
import { afterAll, beforeAll, describe, expect, it } from 'vitest';

import {
  RepoFixture,
  makeIsolatedGitEnv,
  withExternalGit,
  type IsolatedGitEnv,
  type Repo,
} from '@git-averse/git-fixtures';

import { readModelOfRepo } from './repo-model.js';
import { createTestSession } from './test-session.js';

let env: IsolatedGitEnv;
let repo: Repo;
beforeAll(async () => {
  env = await makeIsolatedGitEnv();
  repo = await RepoFixture.in(env)
    .commit('a', { files: { 'a.txt': 'a\n', 'run.sh': '#!/bin/sh\n' } })
    .commit('same-tree', { allowEmpty: true })
    .commit('b', { files: { 'dir/b é.txt': 'b\r\n' } })
    .build();
  // A non-default mode, made outside the builder (which has no mode option).
  await withExternalGit(repo, async (git) => {
    await git(['update-index', '--chmod=+x', 'run.sh']);
    await git(['commit', '-m', 'exec']);
  });
});
afterAll(async () => {
  await repo.dispose();
  await env.dispose();
});

const text = (b: Uint8Array | undefined) => new TextDecoder().decode(b);

describe('readModelOfRepo', () => {
  it('loads every file of every commit, sharing listings between commits with one tree', async () => {
    const model = await readModelOfRepo(repo);
    const { blobs, modes, commits } = model.data;
    const a = repo.oid('a');
    const sameTree = repo.oid('same-tree');
    expect(commits.find((c) => c.oid === sameTree)?.tree).toBe(
      commits.find((c) => c.oid === a)?.tree,
    );
    expect(text(blobs[`${a}:a.txt`])).toBe('a\n');
    expect(text(blobs[`${sameTree}:a.txt`])).toBe('a\n');
    expect(blobs[`${a}:dir/b é.txt`]).toBeUndefined();
    expect(text(blobs[`${repo.oid('b')}:dir/b é.txt`])).toBe('b\r\n');
    const head = (await repo.state()).head.oid ?? '';
    expect(modes?.[`${head}:run.sh`]).toBe('100755');
    expect(modes?.[`${head}:a.txt`]).toBeUndefined();
  });
});

describe('createTestSession({ repo })', () => {
  it('derives the same observable state as the real repository', async () => {
    const s = await createTestSession({ repo });
    try {
      expect(s.readModel).toBeDefined();
      expect(s.repo).toBe(repo);
      expect(s.info.worktree).toBe(repo.path);
      expect(s.stateBefore).toEqual(await repo.state());
      expect(s.stateBefore?.index.some((l) => l.startsWith('100755 '))).toBe(true);
    } finally {
      await s.dispose();
    }
    // The caller's repository is not disposed with the session.
    expect((await repo.state()).head.kind).toBe('branch');
  });
});
