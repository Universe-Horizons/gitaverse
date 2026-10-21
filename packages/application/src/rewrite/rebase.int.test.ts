/**
 * Rebasing on real repositories: plain and interactive rebases through the pipeline and the
 * real M-29 engine, plans round-tripping through real `git rebase -i`, stops (edit, conflicts)
 * with continue/abort, reword and drop from the graph, ranges, the root, autostash and
 * `--update-refs`, each with undo (journal + `ORIG_HEAD` + abort-if-in-progress) and redo.
 */
import { chmod, mkdtemp, readFile, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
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
import { RebasePlan } from './plan.js';

let env: IsolatedGitEnv;
let scratch: string;
beforeAll(async () => {
  env = await makeIsolatedGitEnv();
  scratch = await mkdtemp(join(tmpdir(), 'rewrite-rebase-'));
});
afterAll(async () => {
  await env.dispose();
  await rm(scratch, { recursive: true, force: true });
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

/** main: base, m1; topic (from base): t1, t2, t3 on separate files. */
const topic = (b: RepoFixtureBuilder) =>
  b
    .commit('base', { files: { 'README.md': 'readme\n' } })
    .branch('topic', { checkout: true })
    .commit('t1', { files: { 't1.txt': 'one\n' } })
    .commit('t2', { files: { 't2.txt': 'two\n' } })
    .commit('t3', { files: { 't3.txt': 'three\n' } })
    .checkout('main')
    .commit('m1', { files: { 'm1.txt': 'main\n' } })
    .checkout('topic');

/** topic's t1 and main's m1 change the same line. */
const clashing = (b: RepoFixtureBuilder) =>
  b
    .commit('base', { files: { 'shared.txt': 'base\n' } })
    .branch('topic', { checkout: true })
    .commit('t1', { files: { 'shared.txt': 'topic\n' } })
    .commit('t2', { files: { 'other.txt': 'other\n' } })
    .checkout('main')
    .commit('m1', { files: { 'shared.txt': 'main\n' } })
    .checkout('topic');

const subjects = async (s: RewriteStack, range: string) =>
  (await s.git(['log', '--reverse', '--format=%s', range])).split('\n').filter((l) => l !== '');

/**
 * Runs `git <args>` with `GIT_SEQUENCE_EDITOR` set to `editor`. The fixture environment pins
 * the variable to `true` (no editor ever opens), which `-c sequence.editor` cannot override,
 * so a shell alias sets it for the one command.
 */
async function withSequenceEditor(
  s: RewriteStack,
  editor: string,
  args: readonly string[],
  expectFail = false,
): Promise<void> {
  const alias = `!f() { GIT_SEQUENCE_EDITOR="$1"; export GIT_SEQUENCE_EDITOR; shift; git "$@"; }; f`;
  await s.repo.git(['-c', `alias.with-editor=${alias}`, 'with-editor', editor, ...args], {
    expectFail,
  });
}

async function editorScript(name: string, body: string): Promise<string> {
  const path = join(scratch, `${name}-${String(Math.random()).slice(2)}.sh`);
  await writeFile(path, `#!/bin/sh\n${body}\n`);
  await chmod(path, 0o755);
  return path;
}

describe('plain rebase', () => {
  it('replays the branch onto main; undo restores the branch, redo moves it again', async () => {
    const s = await open(topic);
    const before = await s.state();
    const r = expectOk(await s.rw.rebase.rebase(s.session, { upstream: 'main' }));
    expect(r.value.status).toBe('completed');
    expect(r.value.target).toEqual({ ref: 'refs/heads/topic', before: s.repo.oid('t3') });
    expect(await subjects(s, 'main..topic')).toEqual(['t1', 't2', 't3']);
    expect(await s.git(['merge-base', 'main', 'topic'])).toBe(s.repo.oid('m1'));
    const after = await s.state();
    expectOk(await s.undo());
    expect(await s.state()).toEqual(before);
    expectOk(await s.redo());
    expect(await s.state()).toEqual(after);
  });

  it('reports upToDate when nothing is to replay', async () => {
    const s = await open(topic);
    expectOk(await s.rw.rebase.rebase(s.session, { upstream: 'main' }));
    const again = expectOk(await s.rw.rebase.rebase(s.session, { upstream: 'main' }));
    expect(again.value.status).toBe('upToDate');
  });

  it('refuses a dirty tree without autostash; autostash keeps the changes', async () => {
    const s = await open(topic);
    await writeFile(join(s.repo.path, 'README.md'), 'dirty\n');
    expectErr(
      await s.rw.rebase.rebase(s.session, { upstream: 'main' }, { autostash: false }),
      'UnstagedChanges',
    );
    const r = expectOk(
      await s.rw.rebase.rebase(s.session, { upstream: 'main' }, { autostash: true }),
    );
    expect(r.value.status).toBe('completed');
    expect(r.value.autostash).toBe('applied');
    expect(await readFile(join(s.repo.path, 'README.md'), 'utf8')).toBe('dirty\n');
  });

  it('rebases a range of another branch onto main (to); undo returns to the old branch', async () => {
    const s = await open((b) => topic(b).checkout('main'));
    const before = await s.state();
    const r = expectOk(
      await s.rw.rebase.rebase(s.session, { onto: 'main', from: s.repo.oid('t1'), to: 'topic' }),
    );
    expect(r.value.status).toBe('completed');
    expect(r.value.post.ref).toBe('refs/heads/topic');
    expect(await subjects(s, 'main..topic')).toEqual(['t2', 't3']);
    expectOk(await s.undo());
    expect(await s.state()).toEqual(before);
  });

  it('moves stacked branches with update-refs; undo restores both', async () => {
    const s = await open((b) => topic(b).branch('stacked', { at: 't2' }));
    const before = await s.state();
    expectOk(await s.rw.rebase.rebase(s.session, { upstream: 'main' }, { updateRefs: true }));
    const after = await s.state();
    expect(after.refs['refs/heads/stacked']).not.toBe(s.repo.oid('t2'));
    expect(await subjects(s, 'main..stacked')).toEqual(['t1', 't2']);
    expectOk(await s.undo());
    expect(await s.state()).toEqual(before);
    expectOk(await s.redo());
    expect(await s.state()).toEqual(after);
  });

  it('warns when the rebase rewrites published commits', async () => {
    const s = await open(topic);
    await s.repo.git(['update-ref', 'refs/remotes/origin/topic', s.repo.oid('t2')]);
    const r = expectOk(await s.rw.rebase.rebase(s.session, { upstream: 'main' }));
    expect(r.warnings.map((w) => w.code)).toContain('rewrite.rewritesPublished');
  });
});

describe('plans and real rebase -i', () => {
  it('plan() equals the todo git writes for the same range', async () => {
    const s = await open(topic);
    const plan = expectOk(await s.rw.rebase.plan(s.session, { upstream: 'main' }));
    expect(plan.isPlain).toBe(true);
    expect(plan.entries.map((e) => ('subject' in e ? e.subject : ''))).toEqual(['t1', 't2', 't3']);
    const out = join(scratch, `todo-${String(Math.random()).slice(2)}`);
    const editor = await editorScript('capture', `cp "$1" "${out}"\nexit 1`);
    await withSequenceEditor(s, editor, ['rebase', '-i', 'main'], true);
    const text = await readFile(out, 'utf8');
    const oids = plan.entries.flatMap((e) => ('oid' in e ? [e.oid] : []));
    const parsed = expectOk(
      RebasePlan.fromTodo(text, { expand: (p) => oids.find((o) => o.startsWith(p)) }),
    );
    expect(parsed.equals(plan)).toBe(true);
    expect(await s.git(['status', '--porcelain'])).toBe('');
  });

  it("the plan's todo text run by git gives the same history as the service", async () => {
    const s = await open(topic);
    const plan = expectOk(await s.rw.rebase.plan(s.session, { upstream: 'main' }));
    // t3 first, t1 dropped, t2 folded into t3 (fixup keeps t3's message).
    const edited = expectOk(expectOk(expectOk(plan.move(2, 0)).drop(1)).fixup(2));
    expect(edited.entries.map((e) => e.action)).toEqual(['pick', 'drop', 'fixup']);
    const todoFile = join(scratch, `plan-${String(Math.random()).slice(2)}`);
    await writeFile(todoFile, edited.toTodo());
    const editor = await editorScript('feed', `cp "${todoFile}" "$1"`);
    await s.repo.git(['branch', 'via-git', 'topic']);
    await s.repo.git(['checkout', '-q', 'via-git']);
    await withSequenceEditor(s, editor, ['rebase', '-i', 'main']);
    await s.repo.git(['checkout', '-q', 'topic']);
    const r = expectOk(await s.rw.rebase.run(s.session, edited));
    expect(r.value.status).toBe('completed');
    expect(await subjects(s, 'main..topic')).toEqual(await subjects(s, 'main..via-git'));
    expect(await s.git(['rev-parse', 'topic^{tree}'])).toBe(
      await s.git(['rev-parse', 'via-git^{tree}']),
    );
    expect(await subjects(s, 'main..topic')).toEqual(['t3']);
  });

  it('runs reword, squash with a new message, exec and pick', async () => {
    const s = await open(topic);
    const plan = expectOk(await s.rw.rebase.plan(s.session, { upstream: 'main' }));
    let p = expectOk(plan.reword(0, 'T1 reworded ✓\n\nWith a body.\n'));
    p = expectOk(p.squash(1, 'T1+T2 together\n\nSquashed body ✓\n'));
    p = expectOk(p.insert(2, { action: 'exec', command: 'test -f t2.txt' }));
    expect(p.isPlain).toBe(false);
    const r = expectOk(await s.rw.rebase.run(s.session, p));
    expect(r.value.status).toBe('completed');
    expect(await subjects(s, 'main..topic')).toEqual(['T1+T2 together', 't3']);
    expect(await s.git(['log', '--format=%B', '-1', 'topic~1'])).toBe(
      'T1+T2 together\n\nSquashed body ✓',
    );
    expect(await s.git(['ls-tree', '--name-only', 'topic~1'])).toContain('t2.txt');
    expectOk(await s.undo());
    expect(await s.oid('topic')).toBe(s.repo.oid('t3'));
  });

  it('fixup -C keeps the fixup commit message; a failing exec stops', async () => {
    const s = await open(topic);
    const plan = expectOk(await s.rw.rebase.plan(s.session, { upstream: 'main' }));
    const p = expectOk(
      expectOk(plan.fixup(1, { keepMessage: true })).insert(3, {
        action: 'exec',
        command: 'false',
      }),
    );
    const r = expectOk(await s.rw.rebase.run(s.session, p));
    expect(r.value.status).toBe('stopped');
    expect(r.value.reason).toBe('exec');
    expectOk(await s.rw.operationState.continue(s.session));
    expect(await subjects(s, 'main..topic')).toEqual(['t2', 't3']);
  });

  it('refuses an invalid plan before running (InvalidArgument), changing nothing', async () => {
    const s = await open(topic);
    const plan = expectOk(await s.rw.rebase.plan(s.session, { upstream: 'main' }));
    const bad = expectOk(plan.setAction(0, 'squash'));
    const state = await s.state();
    expectErr(await s.rw.rebase.run(s.session, bad), 'InvalidArgument');
    expect(await s.state()).toEqual(state);
    const noRange = RebasePlan.of(plan.entries);
    expectErr(await s.rw.rebase.run(s.session, noRange), 'InvalidArgument');
  });
});

describe('stops', () => {
  it('stops at edit, continues, and undo finds the conclusion through ORIG_HEAD', async () => {
    const s = await open(topic);
    const before = await s.state();
    const plan = expectOk(await s.rw.rebase.plan(s.session, { upstream: 'main' }));
    const r = expectOk(await s.rw.rebase.run(s.session, expectOk(plan.edit(1))));
    expect(r.value.status).toBe('stopped');
    expect(r.value.reason).toBe('edit');
    const banner = expectOk(await s.rw.operationState.get(s.session));
    expect(banner.kind).toBe('rebase');
    expect(banner.actions).toEqual({ continue: true, skip: true, abort: true });
    expect(banner.sides.theirs).toBe('topic');
    const c = expectOk(await s.rw.rebase.continue(s.session));
    expect(c.value.status).toBe('completed');
    expect(await subjects(s, 'main..topic')).toEqual(['t1', 't2', 't3']);
    const u = expectOk(await s.rw.undo.undo(s.session));
    expect(u.aborted).toBeUndefined();
    expect(u.entry?.type).toBe('rebase');
    expect(await s.state()).toEqual(before);
  });

  it('stops on conflicts; undo aborts the rebase and restores everything', async () => {
    const s = await open(clashing);
    const before = await s.state();
    const r = expectOk(await s.rw.rebase.rebase(s.session, { upstream: 'main' }));
    expect(r.value.status).toBe('stopped');
    expect(r.value.reason).toBe('conflicts');
    expect(r.value.conflicts.map((c) => c.path)).toEqual(['shared.txt']);
    const list = expectOk(await s.rw.conflicts.list(s.session));
    // During a rebase "ours" is the branch rebased onto, "theirs" the replayed branch.
    expect(list.sides).toEqual({ ours: 'main', theirs: 'topic' });
    const banner = expectOk(await s.rw.operationState.get(s.session));
    expect(banner.actions.continue).toBe(false);
    const u = expectOk(await s.rw.undo.undo(s.session));
    expect(u.aborted).toBe('rebase');
    expect(u.entry?.type).toBe('rebase');
    expect(await s.state()).toEqual(before);
  });

  it('resolves a conflict, continues to the end, and undo restores the branch', async () => {
    const s = await open(clashing);
    const before = await s.state();
    expectOk(await s.rw.rebase.rebase(s.session, { upstream: 'main' }));
    expectOk(
      await s.rw.conflicts.resolve(s.session, 'shared.txt', { kind: 'text', text: 'both\n' }),
    );
    const c = expectOk(await s.rw.operationState.continue(s.session, { expect: 'rebase' }));
    expect(c.value.status).toBe('completed');
    expect(await readFile(join(s.repo.path, 'shared.txt'), 'utf8')).toBe('both\n');
    expectOk(await s.rw.undo.undo(s.session));
    expect(await s.state()).toEqual(before);
  });

  it('skips the conflicting commit', async () => {
    const s = await open(clashing);
    expectOk(await s.rw.rebase.rebase(s.session, { upstream: 'main' }));
    const k = expectOk(await s.rw.rebase.skip(s.session));
    expect(k.value.status).toBe('completed');
    expect(await subjects(s, 'main..topic')).toEqual(['t2']);
  });

  it('a stopped rebase cannot be redone', async () => {
    const s = await open(clashing);
    expectOk(await s.rw.rebase.rebase(s.session, { upstream: 'main' }));
    expectOk(await s.rw.undo.undo(s.session));
    expectErr(await s.redo(), 'PreconditionFailed');
  });

  it('refuses continue with the wrong expected operation (Stale)', async () => {
    const s = await open(clashing);
    expectOk(await s.rw.rebase.rebase(s.session, { upstream: 'main' }));
    expectErr(await s.rw.merge.continue(s.session), 'Stale');
    expectOk(await s.rw.rebase.abort(s.session));
    expectErr(await s.rw.rebase.abort(s.session), 'PreconditionFailed');
  });
});

describe('graph edits (F-095)', () => {
  it('rewords a middle commit; descendants are replayed; undo restores', async () => {
    const s = await open(topic);
    const before = await s.state();
    const r = expectOk(await s.rw.rebase.reword(s.session, s.repo.oid('t2'), 'Second ✓\n'));
    expect(r.value.status).toBe('completed');
    expect(await subjects(s, `${s.repo.oid('base')}..topic`)).toEqual(['t1', 'Second ✓', 't3']);
    expect(await s.oid('topic~2')).toBe(s.repo.oid('t1'));
    expectOk(await s.undo());
    expect(await s.state()).toEqual(before);
  });

  it('rewords the root commit and HEAD itself', async () => {
    const s = await open(topic);
    expectOk(await s.rw.rebase.reword(s.session, s.repo.oid('base'), 'Root\n'));
    expect((await subjects(s, 'topic'))[0]).toBe('Root');
    const head = await s.oid('HEAD');
    expectOk(await s.rw.rebase.reword(s.session, head, 'Last\n'));
    expect(await s.git(['log', '-1', '--format=%s'])).toBe('Last');
  });

  it('drops commits from the history', async () => {
    const s = await open(topic);
    expectOk(await s.rw.rebase.drop(s.session, [s.repo.oid('t3'), s.repo.oid('t1')]));
    expect(await subjects(s, `${s.repo.oid('base')}..topic`)).toEqual(['t2']);
  });

  it('refuses commits outside HEAD, merges, and merges in between', async () => {
    const s = await open((b) =>
      topic(b)
        .checkout('main')
        .merge('topic', { noFf: true, label: 'merge' })
        .commit('after', { files: { 'after.txt': 'x\n' } }),
    );
    const state = await s.state();
    // A merge lies between these commits and HEAD.
    expectErr(await s.rw.rebase.reword(s.session, s.repo.oid('m1'), 'x\n'), 'PreconditionFailed');
    expectErr(await s.rw.rebase.reword(s.session, s.repo.oid('base'), 'x\n'), 'PreconditionFailed');
    // The merge itself.
    expectErr(
      await s.rw.rebase.reword(s.session, s.repo.oid('merge'), 'm\n'),
      'PreconditionFailed',
    );
    expectErr(await s.rw.rebase.drop(s.session, []), 'InvalidArgument');
    await s.repo.git(['checkout', '-q', 'topic']);
    // Not in the history of HEAD.
    expectErr(await s.rw.rebase.reword(s.session, s.repo.oid('m1'), 'm\n'), 'PreconditionFailed');
    expectErr(await s.rw.rebase.reword(s.session, 'not-an-oid', 'm\n'), 'InvalidArgument');
    expect((await s.state()).refs).toEqual(state.refs);
  });
});
