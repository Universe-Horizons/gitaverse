/**
 * Integration (I): OperationStateReader and StatusV2Parser against repositories left in the middle
 * of merge, rebase (merge and apply backends), cherry-pick, revert and bisect by real git.
 */
import { readFile, stat } from 'node:fs/promises';

import { afterAll, beforeAll, describe, expect, it } from 'vitest';

import { parseRepoId, parseRepoPath, type RepositoryInfo } from '@git-averse/domain';
import {
  makeIsolatedGitEnv,
  RepoFixture,
  type IsolatedGitEnv,
  type Repo,
  type RepoFixtureBuilder,
} from '@git-averse/git-fixtures';
import { AppError, err, ok, type AsyncResult } from '@git-averse/kernel';

import { unwrap } from '../__fixtures__/bytes.js';
import { RevParseParser } from '../repo/rev-parse-parser.js';

import { OperationStateReader, type OperationStateFileSystem } from './operation-state-reader.js';
import { StatusV2Parser } from './status-v2-parser.js';

/** The two FileSystemPort members the reader needs, over node:fs. */
const nodeFs: OperationStateFileSystem = {
  async readText(path): AsyncResult<string> {
    try {
      return ok(await readFile(path, 'utf8'));
    } catch (e) {
      const code = (e as NodeJS.ErrnoException).code === 'ENOENT' ? 'NotFound' : 'Io';
      return err(
        AppError.create({
          code,
          message: { key: 'test.fs', fallback: String(e) },
          details: { path },
        }),
      );
    }
  },
  async stat(path) {
    try {
      const s = await stat(path);
      return ok({ kind: s.isDirectory() ? 'directory' : 'file' });
    } catch {
      return ok(null);
    }
  },
};

let env: IsolatedGitEnv;
const repos: Repo[] = [];

beforeAll(async () => {
  env = await makeIsolatedGitEnv();
});

afterAll(async () => {
  for (const r of repos) await r.dispose();
  await env.dispose();
});

async function build(recipe: (b: RepoFixtureBuilder) => RepoFixtureBuilder): Promise<Repo> {
  const repo = await recipe(RepoFixture.in(env)).build();
  repos.push(repo);
  return repo;
}

async function info(repo: Repo): Promise<RepositoryInfo> {
  const g = ['-c', 'core.quotepath=false'];
  const out = await repo.git([...g, ...RevParseParser.args], { expectFail: true });
  const sym = await repo.git([...g, ...RevParseParser.symbolicRefArgs], { expectFail: true });
  const d = unwrap(new RevParseParser().parseAll(out.stdout, repo.path, sym.stdout));
  return {
    id: unwrap(parseRepoId(d.id)),
    worktree: d.worktree,
    gitDir: unwrap(parseRepoPath(d.gitDir)),
    commonDir: d.commonDir,
    isBare: d.isBare,
    isShallow: d.isShallow,
    objectFormat: d.objectFormat,
  };
}

async function operation(repo: Repo) {
  return unwrap(await new OperationStateReader(nodeFs).read(await info(repo)));
}

async function status(repo: Repo) {
  const out = await repo.git([
    'status',
    '--porcelain=v2',
    '-z',
    '--branch',
    '--untracked-files=all',
  ]);
  return unwrap(new StatusV2Parser().parseAll(out.stdout, { untrackedMode: 'all' }));
}

/** Two branches editing the same line of `f.txt`, plus a clean commit on topic. */
const diverged = (b: RepoFixtureBuilder): RepoFixtureBuilder =>
  b
    .commit('base', { files: { 'f.txt': 'base\n' } })
    .branch('topic', { checkout: true })
    .commit('t1', { files: { 'f.txt': 'topic\n' } })
    .commit('t2', { files: { 'other.txt': 'other\n' } })
    .checkout('main')
    .commit('m1', { files: { 'f.txt': 'main\n' } });

describe('OperationStateReader on real repositories', () => {
  it('reports none for a clean repository', async () => {
    const repo = await build((b) => b.commit('a', { files: { 'a.txt': 'a\n' } }));
    expect(await operation(repo)).toEqual({ kind: 'none' });
  });

  it('reports a conflicted merge with its head and the unmerged entry', async () => {
    const repo = await build(diverged);
    await repo.git(['merge', 'topic'], { expectFail: true });
    expect(await operation(repo)).toEqual({ kind: 'merge', heads: [repo.oid('t2')] });
    expect((await status(repo)).entries.map((e) => [e.path, e.index, e.conflict])).toEqual([
      ['other.txt', 'A', undefined],
      ['f.txt', 'U', 'bothModified'],
    ]);
  });

  it('reports a stopped merge-backend rebase with progress', async () => {
    const repo = await build((b) => diverged(b).checkout('topic'));
    await repo.git(['rebase', '--merge', 'main'], { expectFail: true });
    // Since git 2.26 the merge backend is the sequencer and writes rebase-merge/interactive, so
    // git status itself calls this an interactive rebase.
    expect(await operation(repo)).toEqual({
      kind: 'rebase',
      interactive: true,
      onto: repo.oid('m1'),
      headName: 'refs/heads/topic',
      current: 1,
      total: 2,
    });
    expect((await status(repo)).head.kind).toBe('detached');
  });

  it('reports an interactive rebase', async () => {
    const repo = await build((b) => diverged(b).checkout('topic'));
    await repo.git(['rebase', '-i', 'main'], { expectFail: true });
    expect(await operation(repo)).toMatchObject({
      kind: 'rebase',
      interactive: true,
      headName: 'refs/heads/topic',
    });
  });

  it('reports an apply-backend rebase', async () => {
    const repo = await build((b) => diverged(b).checkout('topic'));
    await repo.git(['rebase', '--apply', 'main'], { expectFail: true });
    expect(await operation(repo)).toMatchObject({
      kind: 'rebase',
      interactive: false,
      headName: 'refs/heads/topic',
      current: 1,
      total: 2,
    });
  });

  it('reports a conflicted cherry-pick and revert', async () => {
    const pick = await build(diverged);
    await pick.git(['cherry-pick', pick.oid('t1')], { expectFail: true });
    expect(await operation(pick)).toEqual({ kind: 'cherryPick', head: pick.oid('t1') });

    const revert = await build((b) =>
      b
        .commit('a', { files: { 'f.txt': 'one\n' } })
        .commit('b', { files: { 'f.txt': 'two\n' } })
        .commit('c', { files: { 'f.txt': 'three\n' } }),
    );
    await revert.git(['revert', '--no-edit', revert.oid('b')], { expectFail: true });
    expect(await operation(revert)).toEqual({ kind: 'revert', head: revert.oid('b') });
  });

  it('reports bisect', async () => {
    const repo = await build((b) =>
      b
        .commit('a', { files: { 'f.txt': '1\n' } })
        .commit('b', { files: { 'f.txt': '2\n' } })
        .commit('c', { files: { 'f.txt': '3\n' } }),
    );
    await repo.git(['bisect', 'start', repo.oid('c'), repo.oid('a')]);
    expect(await operation(repo)).toEqual({ kind: 'bisect' });
  });

  it('reads the per-worktree state of a linked worktree', async () => {
    const repo = await build((b) => diverged(b).worktree('wt', { branch: 'topic' }));
    const list = await repo.git(['worktree', 'list', '--porcelain']);
    const wtPath = new TextDecoder()
      .decode(list.stdout)
      .split('\n')
      .filter((l) => l.startsWith('worktree '))
      .map((l) => l.slice(9))[1];
    if (wtPath === undefined) throw new Error('linked worktree missing');
    await repo.git(['merge', 'main'], { cwd: wtPath, expectFail: true });
    const out = await repo.git(RevParseParser.args, { cwd: wtPath, expectFail: true });
    const sym = await repo.git(RevParseParser.symbolicRefArgs, { cwd: wtPath, expectFail: true });
    const d = unwrap(new RevParseParser().parseAll(out.stdout, wtPath, sym.stdout));
    expect(unwrap(await new OperationStateReader(nodeFs).read(d))).toEqual({
      kind: 'merge',
      heads: [repo.oid('m1')],
    });
    // The main worktree is not affected.
    expect(await operation(repo)).toEqual({ kind: 'none' });
  });
});
