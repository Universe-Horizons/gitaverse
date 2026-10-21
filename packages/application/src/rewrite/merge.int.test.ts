/**
 * Merging on real repositories through the pipeline and the real M-29 engine: fast-forward and
 * merge commits, conflicts concluded or aborted, the merge preview against the actual merge,
 * fast-forwarding other branches, squash merges, each with undo and redo checked against
 * `observableState`.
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

/** main: a, b; feature (from a): f1, f2 touching other files. */
const diverged = (b: RepoFixtureBuilder) =>
  b
    .commit('a', { files: { 'README.md': 'hello\n', 'shared.txt': 'one\ntwo\nthree\n' } })
    .branch('feature', { checkout: true })
    .commit('f1', { files: { 'feature.txt': 'feature\n' } })
    .commit('f2', { files: { 'shared.txt': 'one\ntwo\nthree\nfour\n' } })
    .checkout('main')
    .commit('b', { files: { 'main.txt': 'main\n' } });

/** main and feature change the same line of shared.txt. */
const conflicting = (b: RepoFixtureBuilder) =>
  b
    .commit('a', { files: { 'shared.txt': 'base\n' } })
    .branch('feature', { checkout: true })
    .commit('f', { files: { 'shared.txt': 'feature side\n' } })
    .checkout('main')
    .commit('m', { files: { 'shared.txt': 'main side\n' } });

const read = (s: RewriteStack, rel: string) => readFile(join(s.repo.path, rel), 'utf8');

describe('merge', () => {
  it('fast-forwards when possible; undo puts the branch back, redo forward again', async () => {
    const s = await open((b) =>
      b
        .commit('a', { files: { 'a.txt': 'a\n' } })
        .branch('feature', { checkout: true })
        .commit('f', { files: { 'f.txt': 'f\n' } })
        .checkout('main'),
    );
    const before = await s.state();
    const r = expectOk(await s.rw.merge.merge(s.session, 'feature'));
    expect(r.value.status).toBe('fastForward');
    expect(r.value.pre.oid).toBe(s.repo.oid('a'));
    expect(r.value.post).toEqual({ ref: 'refs/heads/main', oid: s.repo.oid('f') });
    expect(r.value.refs).toEqual([
      { ref: 'refs/heads/main', before: s.repo.oid('a'), after: s.repo.oid('f') },
    ]);
    const after = await s.state();
    expect(after.refs['refs/heads/main']).toBe(s.repo.oid('f'));
    expectOk(await s.undo());
    expect(await s.state()).toEqual(before);
    expectOk(await s.redo());
    expect(await s.state()).toEqual(after);
  });

  it('makes a merge commit with a unicode message (no-ff); undo and redo round-trip', async () => {
    const s = await open(diverged);
    const before = await s.state();
    const message = 'Merge feature — ünïcødé ✓\n\nBody line.\n';
    const r = expectOk(await s.rw.merge.merge(s.session, 'feature', { ff: 'no', message }));
    expect(r.value.status).toBe('merged');
    expect(await s.git(['log', '-1', '--format=%B'])).toBe(message.trim());
    expect(await s.git(['rev-list', '--parents', '-1', 'HEAD'])).toContain(s.repo.oid('f2'));
    const after = await s.state();
    expectOk(await s.undo());
    expect(await s.state()).toEqual(before);
    expectOk(await s.redo());
    expect(await s.state()).toEqual(after);
  });

  it('refuses ff only when diverged (NonFastForward), changing nothing', async () => {
    const s = await open(diverged);
    const before = await s.state();
    expectErr(await s.rw.merge.merge(s.session, 'feature', { ff: 'only' }), 'NonFastForward');
    expect(await s.state()).toEqual(before);
    expect(s.journal.entries(s.session)).toHaveLength(0);
  });

  it('reports upToDate for an ancestor and undo is a no-op', async () => {
    const s = await open(diverged);
    const before = await s.state();
    const r = expectOk(await s.rw.merge.merge(s.session, s.repo.oid('a')));
    expect(r.value.status).toBe('upToDate');
    expectOk(await s.undo());
    expect(await s.state()).toEqual(before);
  });

  it('stops on conflicts; the undo service aborts and restores the state before', async () => {
    const s = await open(conflicting);
    const before = await s.state();
    const r = expectOk(await s.rw.merge.merge(s.session, 'feature'));
    expect(r.value.status).toBe('stopped');
    expect(r.value.reason).toBe('conflicts');
    expect(r.value.operation).toBe('merge');
    expect(r.value.conflicts.map((c) => c.path)).toEqual(['shared.txt']);
    expect(await read(s, 'shared.txt')).toContain('<<<<<<<');
    // The pipeline itself refuses undo while the merge is in progress.
    expectErr(await s.undo(), 'OperationInProgress');
    const step = expectOk(await s.rw.undo.next(s.session));
    expect(step.kind).toBe('abortThenUndo');
    const u = expectOk(await s.rw.undo.undo(s.session));
    expect(u.aborted).toBe('merge');
    expect(u.entry?.type).toBe('merge');
    expect(await s.state()).toEqual(before);
    expectErr(await s.undo(), 'NotFound');
  });

  it('a conflicted merge concluded with continue is undone through its entry', async () => {
    const s = await open(conflicting);
    const before = await s.state();
    expectOk(await s.rw.merge.merge(s.session, 'feature'));
    await writeFile(join(s.repo.path, 'shared.txt'), 'resolved\n');
    expectOk(await s.rw.conflicts.markResolved(s.session, ['shared.txt']));
    const c = expectOk(await s.rw.merge.continue(s.session));
    expect(c.value.status).toBe('completed');
    expect(await s.git(['rev-list', '--count', 'HEAD^@'])).not.toBe('');
    const u = expectOk(await s.rw.undo.undo(s.session));
    expect(u.aborted).toBeUndefined();
    expect(u.entry?.type).toBe('merge');
    expect(await s.state()).toEqual(before);
  });

  it('refuses undo when the branch moved after the merge (UndoConflict), nothing changes', async () => {
    const s = await open(diverged);
    expectOk(await s.rw.merge.merge(s.session, 'feature', { ff: 'no' }));
    await s.repo.git(['commit', '--allow-empty', '-q', '-m', 'later']);
    const moved = await s.state();
    expectErr(await s.undo(), 'UndoConflict');
    expect(await s.state()).toEqual(moved);
  });

  it('keeps uncommitted work across undo (reset --keep)', async () => {
    const s = await open(diverged);
    expectOk(await s.rw.merge.merge(s.session, 'feature', { ff: 'no' }));
    await writeFile(join(s.repo.path, 'README.md'), 'work in progress\n');
    expectOk(await s.undo());
    expect(await read(s, 'README.md')).toBe('work in progress\n');
    expect(await s.oid('HEAD')).toBe(s.repo.oid('b'));
  });

  it('refuses unrelated histories unless allowed', async () => {
    const s = await open((b) =>
      b
        .commit('a', { files: { 'a.txt': 'a\n' } })
        .orphan('other')
        .commit('o', { files: { 'o.txt': 'o\n' } })
        .checkout('main'),
    );
    expectErr(await s.rw.merge.merge(s.session, 'other'), 'UnrelatedHistories');
    const r = expectOk(
      await s.rw.merge.merge(s.session, 'other', { allowUnrelatedHistories: true }),
    );
    expect(r.value.status).toBe('merged');
  });

  it('rejects an unknown source before running (UnknownRevision)', async () => {
    const s = await open(diverged);
    expectErr(await s.rw.merge.merge(s.session, 'no-such-branch'), 'UnknownRevision');
  });
});

describe('merge preview', () => {
  it('matches the actual merge: same tree for a clean merge', async () => {
    const s = await open(diverged);
    const a = expectOk(await s.rw.merge.analyze(s.session, 'feature'));
    expect(a.upToDate).toBe(false);
    expect(a.fastForward).toBe(false);
    expect(a.mergeBase).toBe(s.repo.oid('a'));
    expect(a.preview?.clean).toBe(true);
    expectOk(await s.rw.merge.merge(s.session, 'feature', { ff: 'no' }));
    expect(await s.git(['rev-parse', 'HEAD^{tree}'])).toBe(a.preview?.tree);
  });

  it('predicts the conflicted paths of the actual merge', async () => {
    const s = await open(conflicting);
    const before = await s.state();
    const a = expectOk(await s.rw.merge.analyze(s.session, 'feature'));
    expect(a.preview?.clean).toBe(false);
    expect(a.preview?.conflicts.map((c) => c.path)).toEqual(['shared.txt']);
    expect(await s.state()).toEqual(before);
    const r = expectOk(await s.rw.merge.merge(s.session, 'feature'));
    expect(r.value.conflicts.map((c) => c.path)).toEqual(['shared.txt']);
  });

  it('says fast-forward and up to date without a preview', async () => {
    const s = await open(diverged);
    const up = expectOk(await s.rw.merge.analyze(s.session, s.repo.oid('a')));
    expect(up.upToDate).toBe(true);
    expect(up.preview).toBeUndefined();
    const ff = expectOk(await s.rw.merge.analyze(s.session, 'main', { ours: 'feature~1' }));
    expect(ff.fastForward).toBe(false);
    const ff2 = expectOk(await s.rw.merge.analyze(s.session, 'main', { ours: s.repo.oid('a') }));
    expect(ff2.fastForward).toBe(true);
  });
});

describe('fast-forward', () => {
  it('moves a branch that is not checked out; undo and redo with compare-and-swap', async () => {
    const s = await open((b) =>
      b
        .commit('a', { files: { 'a.txt': 'a\n' } })
        .branch('behind')
        .commit('b', { files: { 'b.txt': 'b\n' } }),
    );
    const before = await s.state();
    const r = expectOk(await s.rw.merge.fastForward(s.session, 'main', { branch: 'behind' }));
    expect(r.value.status).toBe('fastForward');
    const after = await s.state();
    expect(after.refs['refs/heads/behind']).toBe(s.repo.oid('b'));
    expect(after.head).toEqual(before.head);
    expectOk(await s.undo());
    expect(await s.state()).toEqual(before);
    expectOk(await s.redo());
    expect(await s.state()).toEqual(after);
  });

  it('fast-forwards the checked-out branch (worktree follows)', async () => {
    const s = await open((b) =>
      b
        .commit('a', { files: { 'a.txt': 'a\n' } })
        .branch('ahead', { checkout: true })
        .commit('b', { files: { 'b.txt': 'b\n' } })
        .checkout('main'),
    );
    expectOk(await s.rw.merge.fastForward(s.session, 'ahead'));
    expect(await read(s, 'b.txt')).toBe('b\n');
  });

  it('refuses a diverged branch (NonFastForward) and a branch checked out elsewhere', async () => {
    const s = await open((b) => diverged(b).worktree('wt', { branch: 'feature' }));
    expectErr(
      await s.rw.merge.fastForward(s.session, 'feature', { branch: 'main' }),
      'NonFastForward',
    );
    expectErr(
      await s.rw.merge.fastForward(s.session, 'main', { branch: 'feature' }),
      'PreconditionFailed',
    );
  });
});

describe('squash merge', () => {
  it('stages the changes without committing; undo restores index and files; redo stages again', async () => {
    const s = await open(diverged);
    const before = await s.state();
    const r = expectOk(await s.rw.squashMerge.squash(s.session, 'feature'));
    expect(r.value.status).toBe('squashed');
    expect(r.value.post).toEqual(r.value.pre);
    expect(await s.oid('HEAD')).toBe(s.repo.oid('b'));
    const staged = await s.git(['diff', '--cached', '--name-only']);
    expect(staged.split('\n').sort()).toEqual(['feature.txt', 'shared.txt']);
    const after = await s.state();
    expectOk(await s.undo());
    expect(await s.state()).toEqual(before);
    expect(await s.git(['status', '--porcelain'])).toBe('');
    expectOk(await s.redo());
    expect(await s.state()).toEqual(after);
  });

  it('suggests a message listing the squashed commits', async () => {
    const s = await open(diverged);
    const m = expectOk(await s.rw.squashMerge.suggestedMessage(s.session, 'feature'));
    expect(m).toBe('Squashed merge of feature\n\n* f1\n* f2\n');
  });

  it('refuses undo when a squashed file was edited afterwards', async () => {
    const s = await open(diverged);
    expectOk(await s.rw.squashMerge.squash(s.session, 'feature'));
    await writeFile(join(s.repo.path, 'feature.txt'), 'edited\n');
    expectErr(await s.undo(), 'UndoConflict');
    expect(await read(s, 'feature.txt')).toBe('edited\n');
  });

  it('a conflicted squash merge is undone too (no operation in progress)', async () => {
    const s = await open(conflicting);
    const before = await s.state();
    const r = expectOk(await s.rw.squashMerge.squash(s.session, 'feature'));
    expect(r.value.status).toBe('stopped');
    expect(r.value.operation).toBe('none');
    expectOk(await s.undo());
    expect(await s.state()).toEqual(before);
  });
});
