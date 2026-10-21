/**
 * Integration cases of the write engine that are about this implementation rather than the
 * port contracts: argv hygiene on real processes, pool disposal order, patch-algebra output fed
 * to `git apply`, autocrlf repositories, cancellation and real stderr classification.
 */
import { chmod, writeFile } from 'node:fs/promises';
import { join } from 'node:path';

import * as fc from 'fast-check';
import { afterAll, beforeAll, describe, expect, it } from 'vitest';

import {
  PatchAlgebra,
  unsafeRefName,
  unsafeRepoRelativePath,
  unsafeRevspec,
  type FileDiff,
} from '@git-averse/domain';
import { UnifiedDiffParser } from '@git-averse/git-cli-parsers';
import {
  RepoFixture,
  makeIsolatedGitEnv,
  scenarios,
  type IsolatedGitEnv,
  type Repo,
} from '@git-averse/git-fixtures';

import {
  expectErr,
  git,
  gitRaw,
  readWorktree,
  stagedPaths,
} from './__fixtures__/contract-support.js';
import { infoOf, intStack, unwrap, type IntStack } from './__fixtures__/int-stack.js';

let env: IsolatedGitEnv;
let stack: IntStack;
const repos: Repo[] = [];

beforeAll(async () => {
  env = await makeIsolatedGitEnv();
  stack = await intStack(env);
});

afterAll(async () => {
  for (const r of repos) await r.dispose();
  await env.dispose();
});

async function build(name: keyof typeof scenarios, e: IsolatedGitEnv = env): Promise<Repo> {
  const repo = await scenarios[name](RepoFixture.in(e)).build();
  repos.push(repo);
  return repo;
}

/** The worktree diff of one file, parsed like the read engine does. */
async function worktreeDiff(repo: Repo, path: string): Promise<FileDiff> {
  const out = await repo.git([
    '-c',
    'core.quotepath=false',
    'diff',
    '--no-color',
    '--no-ext-diff',
    '--',
    path,
  ]);
  const parsed = new UnifiedDiffParser({}).parseAll(out.stdout);
  const file = unwrap(parsed)[0];
  if (file === undefined) throw new Error('no diff');
  return file;
}

describe('argv hygiene on real processes', () => {
  it('never puts commit, tag or commit-tree messages in argv', async () => {
    const repo = await build('basic');
    const info = infoOf(repo);
    const secretish = 'message-marker-7f3a';
    const before = stack.spawner.spawned.length;
    unwrap(
      await stack.engine.commit.commit(info, { message: `${secretish} commit`, allowEmpty: true }),
    );
    unwrap(
      await stack.engine.tag.create(info, {
        name: unsafeRefName('refs/tags/t'),
        message: `${secretish} tag`,
      }),
    );
    const tree = unwrap(await stack.engine.refUpdate.writeTree(info));
    unwrap(await stack.engine.refUpdate.commitTree(info, tree, [], `${secretish} snapshot`));
    const argv = stack.spawner.spawned.slice(before).flat();
    expect(argv.some((a) => a.includes(secretish))).toBe(false);
    expect(await git(repo, ['log', '-1', '--format=%s'])).toBe(`${secretish} commit`);
  });
});

describe('maintenance and pools', () => {
  it('disposes the repository pools before gc and commit-graph write', async () => {
    const repo = await build('basic');
    const info = infoOf(repo, 'pool-repo');
    const before = stack.pools.disposed.length;
    unwrap(await stack.engine.maintenance.writeCommitGraph(info, { changedPaths: true }));
    unwrap(await stack.engine.maintenance.gc(info, { prune: 'now' }));
    expect(stack.pools.disposed.slice(before)).toEqual(['pool-repo', 'pool-repo']);
    expect(unwrap(await stack.engine.maintenance.hasCommitGraph(info)).present).toBe(true);
  });

  it('returns Cancelled and changes nothing when aborted before gc starts', async () => {
    const repo = await build('basic');
    const ac = new AbortController();
    ac.abort();
    const r = await stack.engine.maintenance.gc(
      infoOf(repo),
      { prune: 'now' },
      { signal: ac.signal },
    );
    expectErr(r, 'Cancelled');
  });
});

describe('patch algebra output applied by git', () => {
  const base = Array.from({ length: 30 }, (_, i) => `line ${String(i + 1)}`).join('\n') + '\n';

  it('stages exactly the selected lines (index only)', async () => {
    const repo = await RepoFixture.in(env)
      .commit('a', { files: { 'dir with space/ü.txt': base } })
      .build();
    repos.push(repo);
    const info = infoOf(repo);
    const changed = base
      .replace('line 3\n', 'line 3 changed\n')
      .replace('line 25\n', 'line 25 changed\n');
    await repo.writeFile('dir with space/ü.txt', changed);
    const file = await worktreeDiff(repo, 'dir with space/ü.txt');
    expect(file.hunks).toHaveLength(2);
    const patch = unwrap(
      PatchAlgebra.build(
        file,
        { path: unsafeRepoRelativePath('dir with space/ü.txt'), hunks: [{ index: 1 }] },
        'stage',
      ),
    );
    unwrap(
      await stack.engine.workingTree.applyPatch(info, patch, {
        index: true,
        worktree: false,
        reverse: false,
      }),
    );
    const staged = await gitRaw(repo, ['show', ':dir with space/ü.txt']);
    expect(staged).toBe(base.replace('line 25\n', 'line 25 changed\n'));
    expect(await readWorktree(repo, 'dir with space/ü.txt')).toBe(changed);
  });

  it('stages any selection of single lines and discards the rest (property, real git)', async () => {
    const repo = await RepoFixture.in(env)
      .commit('a', { files: { 'f.txt': base } })
      .build();
    repos.push(repo);
    const info = infoOf(repo);
    const changedLines = [2, 9, 10, 17, 28];
    await fc.assert(
      fc.asyncProperty(fc.subarray(changedLines, { minLength: 1 }), async (chosen) => {
        await repo.git(['reset', '-q', '--hard']);
        const lines = base.split('\n');
        for (const n of changedLines) lines[n] = `${lines[n] ?? ''} edited`;
        await repo.writeFile('f.txt', lines.join('\n'));
        const file = await worktreeDiff(repo, 'f.txt');
        const selection = file.hunks.map((h, index) => ({
          index,
          lines: h.lines.flatMap((l, i) =>
            l.kind !== 'context' && chosen.some((n) => l.text.startsWith(`line ${String(n + 1)}`))
              ? [i]
              : [],
          ),
        }));
        const patch = PatchAlgebra.build(
          file,
          { path: unsafeRepoRelativePath('f.txt'), hunks: selection },
          'stage',
        );
        if (!patch.ok) throw new Error(patch.error.message.fallback);
        unwrap(
          await stack.engine.workingTree.applyPatch(info, patch.value, {
            index: true,
            worktree: false,
            reverse: false,
            check: true,
          }),
        );
        unwrap(
          await stack.engine.workingTree.applyPatch(info, patch.value, {
            index: true,
            worktree: false,
            reverse: false,
          }),
        );
        // Within one block, a partial selection may reorder lines (patch-algebra keeps
        // unselected deletions as context); membership is what selection decides.
        const staged = (await gitRaw(repo, ['show', ':f.txt'])).split('\n');
        for (const n of changedLines) {
          expect(staged.includes(`line ${String(n + 1)} edited`)).toBe(chosen.includes(n));
          expect(staged.includes(`line ${String(n + 1)}`)).toBe(!chosen.includes(n));
        }
      }),
      { numRuns: 12 },
    );
  });

  it('discards a hunk from the worktree with a reversed discard patch', async () => {
    const repo = await RepoFixture.in(env)
      .commit('a', { files: { 'f.txt': base } })
      .build();
    repos.push(repo);
    const changed = base.replace('line 3\n', 'x\n').replace('line 25\n', 'y\n');
    await repo.writeFile('f.txt', changed);
    const file = await worktreeDiff(repo, 'f.txt');
    const patch = unwrap(
      PatchAlgebra.build(
        file,
        { path: unsafeRepoRelativePath('f.txt'), hunks: [{ index: 0 }] },
        'discard',
      ),
    );
    unwrap(
      await stack.engine.workingTree.applyPatch(infoOf(repo), patch, {
        index: false,
        worktree: true,
        reverse: true,
      }),
    );
    expect(await readWorktree(repo, 'f.txt')).toBe(base.replace('line 25\n', 'y\n'));
  });
});

describe('Windows line endings (core.autocrlf=true)', () => {
  let crlfEnv: IsolatedGitEnv;
  let crlfStack: IntStack;

  beforeAll(async () => {
    crlfEnv = await makeIsolatedGitEnv({ autocrlf: true });
    crlfStack = await intStack(crlfEnv);
  });

  afterAll(async () => {
    await crlfEnv.dispose();
  });

  it('stages, commits and discards CRLF files without changing their bytes', async () => {
    const repo = await RepoFixture.in(crlfEnv)
      .commit('a', { files: { 'w.txt': 'one\r\ntwo\r\n' } })
      .build();
    repos.push(repo);
    const info = infoOf(repo);
    await repo.writeFile('w.txt', 'one\r\ntwo\r\nthree\r\n');
    unwrap(await crlfStack.engine.workingTree.stage(info, [{ path: 'w.txt' }]));
    unwrap(await crlfStack.engine.commit.commit(info, { message: 'crlf' }));
    // Stored normalised (LF) in the repository, CRLF in the worktree.
    expect(await gitRaw(repo, ['cat-file', 'blob', 'HEAD:w.txt'])).toBe('one\ntwo\nthree\n');
    await repo.writeFile('w.txt', 'changed\r\n');
    unwrap(
      await crlfStack.engine.workingTree.discard(info, [{ path: 'w.txt' }], {
        staged: true,
        worktree: true,
      }),
    );
    expect(await readWorktree(repo, 'w.txt')).toBe('one\r\ntwo\r\nthree\r\n');
    const stash = unwrap(await crlfStack.engine.stash.push(info, { message: 'crlf stash' }));
    expect(stash).toBeNull();
  });
});

describe('real stderr classification', () => {
  it('reports IndexLocked for commit, stash and reset while index.lock exists', async () => {
    const repo = await build('index-locked');
    const info = infoOf(repo);
    await repo.writeFile('README.md', 'x\n');
    expectErr(
      await stack.engine.commit.commit(info, { message: 'm', allowEmpty: true }),
      'IndexLocked',
    );
    expectErr(await stack.engine.stash.push(info, {}), 'IndexLocked');
    expectErr(
      await stack.engine.reset.reset(info, { target: unsafeRevspec('HEAD'), mode: 'hard' }),
      'IndexLocked',
    );
  });

  it('reports HookRejected for a failing pre-commit hook with its output, and NotFound for a missing hook', async () => {
    const repo = await build('basic');
    const info = infoOf(repo);
    const hook = join(repo.commonDir, 'hooks', 'pre-commit');
    await writeFile(hook, '#!/bin/sh\necho "line one ✓" >&2\necho "line two" >&2\nexit 3\n');
    await chmod(hook, 0o755);
    const e = expectErr(
      await stack.engine.commit.commit(info, { message: 'm', allowEmpty: true }),
      'HookRejected',
    );
    expect(e.details['hookOutput']).toBe('line one ✓\nline two\n');
    unwrap(await stack.engine.hooks.setEnabled(info, 'pre-commit', false));
    unwrap(
      await stack.engine.commit.commit(info, { message: 'after disabling', allowEmpty: true }),
    );
    expectErr(await stack.engine.hooks.setEnabled(info, 'no-such-hook', true), 'NotFound');
  });

  it('applies and stashes paths with spaces and unicode', async () => {
    const repo = await build('unicode-paths');
    const info = infoOf(repo);
    await repo.writeFile('with space/file name.txt', 'stashed ✓\n');
    await repo.writeFile('日本語/ファイル.md', 'also\n');
    const entry = unwrap(
      await stack.engine.stash.push(info, { paths: [{ path: 'with space/file name.txt' }] }),
    );
    expect(entry?.index).toBe(0);
    expect(await readWorktree(repo, 'with space/file name.txt')).toBe('spaces\n');
    expect(await readWorktree(repo, '日本語/ファイル.md')).toBe('also\n');
    unwrap(
      await stack.engine.stash.applyPaths(info, 0, [{ path: 'with space/file name.txt' }], {
        staged: true,
      }),
    );
    expect(await stagedPaths(repo)).toEqual(['with space/file name.txt']);
    unwrap(
      await stack.engine.workingTree.discard(
        info,
        [{ path: '[glob]{set}.txt' }, { path: 'with space/file name.txt' }],
        { staged: true, worktree: true },
      ),
    );
    expect(await readWorktree(repo, 'with space/file name.txt')).toBe('spaces\n');
  });
});
