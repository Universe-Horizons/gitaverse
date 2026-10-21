/**
 * Cherry-picking on real repositories: one and several commits, conflicts with continue, skip
 * and abort-through-undo, `noCommit`, merges with a mainline, and plans run as an interactive
 * rebase onto HEAD (F-096), each with undo and redo.
 */
import { readFile, writeFile } from 'node:fs/promises';
import { join } from 'node:path';

import { afterAll, afterEach, beforeAll, describe, expect, it } from 'vitest';

import {
  RepoFixture,
  makeIsolatedGitEnv,
  type IsolatedGitEnv,
  type RepoFixtureBuilder,
} from '@git-averse/git-fixtures';

import { expectErr, expectOk } from './__fixtures__/checks.js';
import { openRewriteStack, type RewriteStack } from './__fixtures__/rewrite-stack.js';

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

/** main: base, m1; source (from base): s1, s2, s3 on their own files. */
const sources = (b: RepoFixtureBuilder) =>
  b
    .commit('base', { files: { 'shared.txt': 'base\n' } })
    .branch('source', { checkout: true })
    .commit('s1', { files: { 's1.txt': 'one\n' } })
    .commit('s2', { files: { 's2.txt': 'two\n' } })
    .commit('s3', { files: { 'shared.txt': 'source side\n' } })
    .checkout('main')
    .commit('m1', { files: { 'shared.txt': 'main side\n' } });

const subjects = async (s: RewriteStack, range: string) =>
  (await s.git(['log', '--reverse', '--format=%s', range])).split('\n').filter((l) => l !== '');

describe('cherry-pick', () => {
  it('applies one commit; undo removes it, redo restores the same commit', async () => {
    const s = await open(sources);
    const before = await s.state();
    const r = expectOk(await s.rw.cherryPick.pick(s.session, s.repo.oid('s1')));
    expect(r.value.status).toBe('completed');
    expect(r.value.picked).toBe(1);
    expect(await subjects(s, `${s.repo.oid('m1')}..main`)).toEqual(['s1']);
    const after = await s.state();
    expectOk(await s.undo());
    expect(await s.state()).toEqual(before);
    expectOk(await s.redo());
    expect(await s.state()).toEqual(after);
  });

  it('applies several commits in the given order, with -x', async () => {
    const s = await open(sources);
    expectOk(
      await s.rw.cherryPick.pick(s.session, [s.repo.oid('s2'), s.repo.oid('s1')], {
        recordOrigin: true,
      }),
    );
    expect(await subjects(s, `${s.repo.oid('m1')}..main`)).toEqual(['s2', 's1']);
    expect(await s.git(['log', '-1', '--format=%B'])).toContain(
      `(cherry picked from commit ${s.repo.oid('s1')})`,
    );
  });

  it('stops on conflicts; undo aborts and restores; skip and continue also work', async () => {
    const s = await open(sources);
    const before = await s.state();
    const r = expectOk(
      await s.rw.cherryPick.pick(s.session, [s.repo.oid('s1'), s.repo.oid('s3'), s.repo.oid('s2')]),
    );
    expect(r.value.status).toBe('stopped');
    expect(r.value.operation).toBe('cherryPick');
    const banner = expectOk(await s.rw.operationState.get(s.session));
    expect(banner.kind).toBe('cherryPick');
    expect(banner.sides.ours).toBe('main');
    expect(banner.conflicts.map((c) => c.path)).toEqual(['shared.txt']);
    const u = expectOk(await s.rw.undo.undo(s.session));
    expect(u.aborted).toBe('cherryPick');
    expect(await s.state()).toEqual(before);

    expectOk(
      await s.rw.cherryPick.pick(s.session, [s.repo.oid('s1'), s.repo.oid('s3'), s.repo.oid('s2')]),
    );
    const k = expectOk(await s.rw.cherryPick.skip(s.session));
    expect(k.value.status).toBe('completed');
    expect(await subjects(s, `${s.repo.oid('m1')}..main`)).toEqual(['s1', 's2']);
  });

  it('a conflicted pick continued after resolving is undone through its entry', async () => {
    const s = await open(sources);
    const before = await s.state();
    expectOk(await s.rw.cherryPick.pick(s.session, [s.repo.oid('s3'), s.repo.oid('s2')]));
    await writeFile(join(s.repo.path, 'shared.txt'), 'merged\n');
    expectOk(await s.rw.conflicts.markResolved(s.session, ['shared.txt']));
    const c = expectOk(await s.rw.cherryPick.continue(s.session));
    expect(c.value.status).toBe('completed');
    expect(await subjects(s, `${s.repo.oid('m1')}..main`)).toEqual(['s3', 's2']);
    const u = expectOk(await s.rw.undo.undo(s.session));
    expect(u.entry?.type).toBe('cherryPick');
    expect(await s.state()).toEqual(before);
  });

  it('noCommit stages the changes; undo puts index and files back', async () => {
    const s = await open(sources);
    const before = await s.state();
    const r = expectOk(await s.rw.cherryPick.pick(s.session, s.repo.oid('s1'), { noCommit: true }));
    expect(r.value.staged).toBeDefined();
    expect(await s.git(['diff', '--cached', '--name-only'])).toBe('s1.txt');
    const after = await s.state();
    expectOk(await s.undo());
    expect(await s.state()).toEqual(before);
    expectOk(await s.redo());
    expect(await s.state()).toEqual(after);
  });

  it('picks a merge with a mainline and refuses one without', async () => {
    const s = await open((b) =>
      b
        .commit('base', { files: { 'a.txt': 'a\n' } })
        .branch('side', { checkout: true })
        .commit('x1', { files: { 'x.txt': 'x\n' } })
        .branch('other', { at: 'base', checkout: true })
        .commit('y1', { files: { 'y.txt': 'y\n' } })
        .merge('side', { noFf: true, label: 'merge' })
        .checkout('main'),
    );
    expectErr(await s.rw.cherryPick.pick(s.session, s.repo.oid('merge')), 'InvalidArgument');
    const r = expectOk(await s.rw.cherryPick.pick(s.session, s.repo.oid('merge'), { mainline: 1 }));
    expect(r.value.status).toBe('completed');
    expect(await readFile(join(s.repo.path, 'x.txt'), 'utf8')).toBe('x\n');
    expectErr(
      await s.rw.cherryPick.pick(s.session, s.repo.oid('merge'), { mainline: 0 }),
      'InvalidArgument',
    );
  });

  it('runs a multi-commit plan onto HEAD: reorder, squash with a message, drop', async () => {
    const s = await open(sources);
    const before = await s.state();
    const plan = expectOk(
      await s.rw.cherryPick.plan(s.session, [s.repo.oid('s1'), s.repo.oid('s2'), s.repo.oid('s3')]),
    );
    expect(plan.entries.map((e) => ('subject' in e ? e.subject : ''))).toEqual(['s1', 's2', 's3']);
    const edited = expectOk(expectOk(expectOk(plan.move(1, 0)).squash(1, 'S2 and S1\n')).drop(2));
    const r = expectOk(await s.rw.cherryPick.runPlan(s.session, edited));
    expect(r.value.status).toBe('completed');
    expect(await subjects(s, `${s.repo.oid('m1')}..main`)).toEqual(['S2 and S1']);
    expect(await readFile(join(s.repo.path, 's1.txt'), 'utf8')).toBe('one\n');
    expectOk(await s.undo());
    expect(await s.state()).toEqual(before);
  });

  it('refuses an empty selection and unknown commits', async () => {
    const s = await open(sources);
    expectErr(await s.rw.cherryPick.plan(s.session, []), 'InvalidArgument');
    expectErr(await s.rw.cherryPick.pick(s.session, []), 'InvalidArgument');
    expectErr(await s.rw.cherryPick.pick(s.session, 'xyz'), 'InvalidArgument');
    expectErr(await s.rw.cherryPick.pick(s.session, '0'.repeat(40)));
  });
});
