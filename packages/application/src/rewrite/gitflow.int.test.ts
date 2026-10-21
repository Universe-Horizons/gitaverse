/**
 * Gitflow on real repositories (F-069): AVH-compatible configuration, start, finish of features
 * and releases (tags), all-or-nothing rollback on conflicts, with undo and redo.
 */
import { afterAll, afterEach, beforeAll, describe, expect, it } from 'vitest';

import {
  RepoFixture,
  makeIsolatedGitEnv,
  type IsolatedGitEnv,
  type RepoFixtureBuilder,
} from '@git-averse/git-fixtures';

import { expectErr, expectOk } from './__fixtures__/checks.js';
import { openRewriteStack, type RewriteStack } from './__fixtures__/rewrite-stack.js';

import type { GitflowConfig } from './index.js';

let env: IsolatedGitEnv;
beforeAll(async () => {
  env = await makeIsolatedGitEnv();
});
afterAll(async () => {
  await env.dispose();
});

const stacks: RewriteStack[] = [];
afterEach(async () => {
  for (const s of stacks.splice(0)) await s.dispose();
});

async function open(build: (b: RepoFixtureBuilder) => RepoFixtureBuilder): Promise<RewriteStack> {
  const s = await openRewriteStack(build(RepoFixture.in(env)));
  stacks.push(s);
  return s;
}

const initial = (b: RepoFixtureBuilder) => b.commit('a', { files: { 'README.md': 'hi\n' } });

async function initialised(s: RewriteStack): Promise<GitflowConfig> {
  const cfg = expectOk(await s.rw.gitflow.defaults(s.session));
  const tagged = { ...cfg, versionTagPrefix: 'v' };
  expectOk(await s.rw.gitflow.init(s.session, tagged));
  return tagged;
}

describe('gitflow', () => {
  it('is not set up at first; defaults name main and develop', async () => {
    const s = await open(initial);
    expect(expectOk(await s.rw.gitflow.config(s.session))).toBeNull();
    expect(expectOk(await s.rw.gitflow.branches(s.session))).toEqual([]);
    const d = expectOk(await s.rw.gitflow.defaults(s.session));
    expect(d.main).toBe('main');
    expect(d.develop).toBe('develop');
    expect(d.prefixes.feature).toBe('feature/');
    expectErr(await s.rw.gitflow.start(s.session, 'feature', 'x'), 'PreconditionFailed');
  });

  it('init writes AVH config and creates develop; undo removes both, redo restores', async () => {
    const s = await open(initial);
    const before = await s.state();
    const cfg = await initialised(s);
    expect(await s.git(['config', 'gitflow.branch.master'])).toBe('main');
    expect(await s.git(['config', 'gitflow.prefix.versiontag'])).toBe('v');
    expect(expectOk(await s.rw.gitflow.config(s.session))).toEqual(cfg);
    expect((await s.state()).refs['refs/heads/develop']).toBe(s.repo.oid('a'));
    expectOk(await s.undo());
    expect(await s.state()).toEqual(before);
    expect(expectOk(await s.rw.gitflow.config(s.session))).toBeNull();
    expectOk(await s.redo());
    expect(expectOk(await s.rw.gitflow.config(s.session))).toEqual(cfg);
  });

  it('starts and finishes a feature (merge --no-ff into develop, branch deleted); undo/redo', async () => {
    const s = await open(initial);
    await initialised(s);
    const start = expectOk(await s.rw.gitflow.start(s.session, 'feature', 'login'));
    expect(start.value.branch).toBe('refs/heads/feature/login');
    expect((await s.state()).head.ref).toBe('refs/heads/feature/login');
    await s.repo.writeFile('login.txt', 'login\n');
    await s.repo.git(['add', 'login.txt']);
    await s.repo.git(['commit', '-q', '-m', 'Add login']);
    expect(expectOk(await s.rw.gitflow.branches(s.session))).toEqual([
      { kind: 'feature', name: 'login', ref: 'refs/heads/feature/login' },
    ]);
    const before = await s.state();
    const fin = expectOk(await s.rw.gitflow.finish(s.session, 'feature', 'login'));
    expect(fin.value.mergedInto).toEqual(['refs/heads/develop']);
    const after = await s.state();
    expect(after.head.ref).toBe('refs/heads/develop');
    expect(after.refs['refs/heads/feature/login']).toBeUndefined();
    expect(await s.git(['log', '-1', '--format=%s'])).toBe(
      "Merge branch 'feature/login' into develop",
    );
    expectOk(await s.undo());
    expect(await s.state()).toEqual(before);
    expectOk(await s.redo());
    expect(await s.state()).toEqual(after);
  });

  it('finishes a release into main and develop with an annotated tag', async () => {
    const s = await open(initial);
    await initialised(s);
    expectOk(await s.rw.gitflow.start(s.session, 'release', '1.0'));
    await s.repo.git(['commit', '--allow-empty', '-q', '-m', 'Bump']);
    const fin = expectOk(
      await s.rw.gitflow.finish(s.session, 'release', '1.0', { tagMessage: 'Release 1.0 ✓\n' }),
    );
    expect(fin.value.tag).toBe('refs/tags/v1.0');
    expect(fin.value.mergedInto).toEqual(['refs/heads/main', 'refs/heads/develop']);
    expect(await s.git(['cat-file', '-t', 'v1.0'])).toBe('tag');
    expect(await s.git(['merge-base', '--is-ancestor', 'v1.0', 'develop']).then(() => true)).toBe(
      true,
    );
    expectErr(await s.rw.gitflow.finish(s.session, 'release', '1.0'), 'NotFound');
  });

  it('keeps the branch when asked and rebases a feature first', async () => {
    const s = await open(initial);
    await initialised(s);
    expectOk(await s.rw.gitflow.start(s.session, 'feature', 'x'));
    await s.repo.git(['commit', '--allow-empty', '-q', '-m', 'x1']);
    await s.repo.git(['checkout', '-q', 'develop']);
    await s.repo.git(['commit', '--allow-empty', '-q', '-m', 'd1']);
    expectOk(
      await s.rw.gitflow.finish(s.session, 'feature', 'x', { keepBranch: true, rebase: true }),
    );
    expect((await s.state()).refs['refs/heads/feature/x']).toBeDefined();
    expect(await s.git(['log', '-1', '--format=%s', 'feature/x~1'])).toBe('d1');
  });

  it('rolls everything back when a merge conflicts (Conflict), state unchanged', async () => {
    const s = await open(initial);
    await initialised(s);
    expectOk(await s.rw.gitflow.start(s.session, 'hotfix', '1.0.1'));
    await s.repo.writeFile('README.md', 'hotfix\n');
    await s.repo.git(['commit', '-q', '-am', 'Fix']);
    await s.repo.git(['checkout', '-q', 'develop']);
    await s.repo.writeFile('README.md', 'develop\n');
    await s.repo.git(['commit', '-q', '-am', 'Dev change']);
    await s.repo.git(['checkout', '-q', 'hotfix/1.0.1']);
    const before = await s.state();
    const e = expectErr(await s.rw.gitflow.finish(s.session, 'hotfix', '1.0.1'), 'Conflict');
    expect(e.details['step']).toBe('merge:develop');
    expect(await s.state()).toEqual(before);
    expect(expectOk(await s.rw.operationState.get(s.session)).kind).toBe('none');
  });

  it('refuses a dirty tree, a missing branch and an existing tag', async () => {
    const s = await open(initial);
    await initialised(s);
    expectErr(await s.rw.gitflow.finish(s.session, 'feature', 'none'), 'NotFound');
    expectOk(await s.rw.gitflow.start(s.session, 'release', '2.0'));
    await s.repo.writeFile('README.md', 'dirty\n');
    expectErr(await s.rw.gitflow.finish(s.session, 'release', '2.0'), 'UnstagedChanges');
    await s.repo.git(['checkout', '-q', '--', 'README.md']);
    await s.repo.git(['tag', 'v2.0']);
    expectErr(await s.rw.gitflow.finish(s.session, 'release', '2.0'), 'PreconditionFailed');
    expectErr(await s.rw.gitflow.start(s.session, 'release', '2.0'), 'PreconditionFailed');
  });
});
