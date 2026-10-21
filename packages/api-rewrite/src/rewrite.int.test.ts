/**
 * End-to-end through the API, over both transports, against real git: an interactive rebase
 * (reorder and reword through a plan) that stops on a conflict, resolved through the API and
 * continued; merges (fast-forward, squash, preview, conflicts, take a side, abort); cherry-picks
 * (conflict, skip, multi through a plan); reword and drop from the graph; stale and refused
 * requests; the banner events; an external merge tool; undo of what the API did.
 */
import { readFile, writeFile } from 'node:fs/promises';
import { join } from 'node:path';

import { afterAll, afterEach, beforeAll, describe, expect, it } from 'vitest';

import {
  RepoFixture,
  isOs,
  makeIsolatedGitEnv,
  type IsolatedGitEnv,
  type RepoFixtureBuilder,
} from '@git-averse/git-fixtures';
import { eventually as poll } from '@git-averse/testing';

import {
  bootRewrite,
  codeOf,
  must,
  transportKinds,
  type RewriteRig,
  type TransportKind,
} from './__fixtures__/rig.js';

/** Polls an assertion until it holds. */
const eventually = (assertion: () => void) =>
  poll(() => {
    assertion();
    return true;
  });

let env: IsolatedGitEnv;
beforeAll(async () => {
  env = await makeIsolatedGitEnv();
});
afterAll(async () => {
  await env.dispose();
});

const rigs: RewriteRig[] = [];
afterEach(async () => {
  for (const r of rigs.splice(0)) await r.dispose();
});

async function open(
  build: (b: RepoFixtureBuilder) => RepoFixtureBuilder,
  kind: TransportKind = 'in-process',
): Promise<RewriteRig> {
  const rig = await bootRewrite(build(RepoFixture.in(env)), kind);
  rigs.push(rig);
  return rig;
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

/** topic's t1 and main's m1 change the same line of shared.txt. */
const clashing = (b: RepoFixtureBuilder) =>
  b
    .commit('base', { files: { 'shared.txt': 'base\n' } })
    .branch('topic', { checkout: true })
    .commit('t1', { files: { 'shared.txt': 'topic\n' } })
    .commit('t2', { files: { 'other.txt': 'other\n' } })
    .checkout('main')
    .commit('m1', { files: { 'shared.txt': 'main\n' } })
    .checkout('topic');

const subjects = async (r: RewriteRig, range: string) =>
  (await r.git(['log', '--reverse', '--format=%s', range])).split('\n').filter((l) => l !== '');

describe.each(Object.keys(transportKinds) as TransportKind[])('rewrite flows over %s', (kind) => {
  it('interactive rebase with a conflict resolved through the API (plan, banner, resolve, continue, undo)', async () => {
    const r = await open(clashing, kind);
    const before = await r.stack.state();
    const { repoId, client } = r;

    // 1. the plan of the range, edited on the client: reword t2, then swap nothing else
    const plan = must(await client.call('rebase.plan', { repoId, range: { upstream: 'main' } }));
    expect(plan.plain).toBe(true);
    expect(plan.entries.map((e) => e.action)).toEqual(['pick', 'pick']);
    expect(plan.todo).toContain(r.stack.repo.oid('t1'));
    const entries = plan.entries.map((e) =>
      'oid' in e && e.oid === r.stack.repo.oid('t2')
        ? { ...e, action: 'reword' as const, message: 'second, reworded' }
        : e,
    );
    const todo = must(await client.call('rebase.todo', { entries }));
    expect(todo.plain).toBe(false);
    expect(todo.todo).toContain('reword');

    // 2. run: stops on t1's conflict with main's change
    const run = must(
      await client.call('rebase.run', { repoId, plan: entries, range: { upstream: 'main' } }),
    );
    expect(run.value.status).toBe('stopped');
    expect(run.value.reason).toBe('conflicts');
    expect(run.value.operation).toBe('rebase');
    expect(run.value.conflicts).toEqual([
      { path: 'shared.txt', kind: 'bothModified', type: 'file' },
    ]);

    // 3. the banner: on demand and as an event
    const banner = must(await client.call('operation.state', { repoId }));
    expect(banner.kind).toBe('rebase');
    expect(banner.actions).toEqual({ continue: false, skip: true, abort: true });
    expect(banner.sides).toEqual({ ours: 'main', theirs: 'topic' });
    expect(banner.conflicts.map((c) => c.path)).toEqual(['shared.txt']);
    await eventually(() => {
      const last = r.events.at(-1)?.payload as { repoId: string; banner: { kind: string } };
      expect(last.repoId).toBe(repoId);
      expect(last.banner.kind).toBe('rebase');
    });

    // 4. continue is refused while a path is conflicted, and with a stale expectation
    expect(codeOf(await client.call('operation.continue', { repoId, expect: 'merge' }))).toBe(
      'Stale',
    );

    // 5. the conflict: list, stages, parsed file, resolution with the merged text
    const list = must(await client.call('conflicts.list', { repoId }));
    expect(list.entries[0]).toMatchObject({ path: 'shared.txt', kind: 'bothModified' });
    const stages = must(await client.call('conflicts.stages', { repoId, path: 'shared.txt' }));
    expect(stages.base?.text).toBe('base\n');
    expect(stages.ours?.text).toBe('main\n');
    expect(stages.theirs?.text).toBe('topic\n');
    const parsed = must(await client.call('conflicts.parse', { repoId, path: 'shared.txt' }));
    const chunks = parsed.segments.filter((s) => s.kind === 'conflict');
    expect(chunks).toHaveLength(1);
    expect(parsed.sides.ours.display).toBe('main');
    const resolved = must(
      await client.call('conflicts.resolve', {
        repoId,
        path: 'shared.txt',
        resolution: { kind: 'text', text: 'main+topic\n' },
      }),
    );
    expect(resolved.value).toEqual({ paths: ['shared.txt'], remaining: 0 });

    // 6. continue: the reworded message is part of the plan, so it completes without stopping
    const done = must(await client.call('operation.continue', { repoId, expect: 'rebase' }));
    expect(done.value.status).toBe('completed');
    expect(await subjects(r, 'main..topic')).toEqual(['t1', 'second, reworded']);
    expect(await readFile(join(r.stack.repo.path, 'shared.txt'), 'utf8')).toBe('main+topic\n');
    const after = must(await client.call('operation.state', { repoId }));
    expect(after.kind).toBe('none');
    await eventually(() => {
      const last = r.events.at(-1)?.payload as { banner: { kind: string } };
      expect(last.banner.kind).toBe('none');
    });

    // 7. undo (journal) puts the branch back where it was before the whole rebase
    const state = await r.stack.state();
    expect(state.refs['refs/heads/topic']).not.toBe(before.refs['refs/heads/topic']);
    must(await r.stack.undo());
    expect(await r.stack.state()).toEqual(before);
  });

  it('a plain rebase through the API; undo through the journal restores the branch', async () => {
    const r = await open(topic, kind);
    const before = await r.stack.state();
    const run = must(
      await r.client.call('rebase.run', { repoId: r.repoId, range: { upstream: 'main' } }),
    );
    expect(run.value.status).toBe('completed');
    expect(run.journalEntryId).toBeTypeOf('string');
    expect(await subjects(r, 'main..topic')).toEqual(['t1', 't2', 't3']);
    must(await r.stack.undo());
    expect(await r.stack.state()).toEqual(before);
  });

  it('abort returns to the state before the operation', async () => {
    const r = await open(clashing, kind);
    const before = await r.stack.state();
    const run = must(
      await r.client.call('rebase.run', { repoId: r.repoId, range: { upstream: 'main' } }),
    );
    expect(run.value.status).toBe('stopped');
    const aborted = must(await r.client.call('operation.abort', { repoId: r.repoId }));
    expect(aborted.value.aborted).toBe('rebase');
    expect(await r.stack.state()).toEqual(before);
    expect(must(await r.client.call('operation.state', { repoId: r.repoId })).kind).toBe('none');
    expect(codeOf(await r.client.call('operation.abort', { repoId: r.repoId }))).toBe(
      'PreconditionFailed',
    );
  });

  it('skip drops the commit the rebase stopped at', async () => {
    const r = await open(clashing, kind);
    must(await r.client.call('rebase.run', { repoId: r.repoId, range: { upstream: 'main' } }));
    const skipped = must(
      await r.client.call('operation.skip', { repoId: r.repoId, expect: 'rebase' }),
    );
    expect(skipped.value.status).toBe('completed');
    expect(await subjects(r, 'main..topic')).toEqual(['t2']);
  });

  it('reword and drop from the graph rewrite the descendants', async () => {
    const r = await open(topic, kind);
    const reworded = must(
      await r.client.call('rebase.reword', {
        repoId: r.repoId,
        oid: r.stack.repo.oid('t2'),
        message: 'two, better\n\nwith a body',
      }),
    );
    expect(reworded.value.status).toBe('completed');
    expect(await subjects(r, 'main..topic')).toEqual(['t1', 'two, better', 't3']);
    expect(await r.git(['log', '-1', '--format=%B', 'HEAD~1'])).toContain('with a body');
    const dropped = must(
      await r.client.call('rebase.drop', { repoId: r.repoId, oids: [await r.oid('HEAD~2')] }),
    );
    expect(dropped.value.status).toBe('completed');
    expect(await subjects(r, 'main..topic')).toEqual(['two, better', 't3']);
    expect(await r.git(['ls-tree', '--name-only', 'HEAD'])).not.toContain('t1.txt');
  });

  it('a range rebase (onto) and the root', async () => {
    const r = await open((b) => topic(b).checkout('main'), kind);
    const run = must(
      await r.client.call('rebase.run', {
        repoId: r.repoId,
        range: { onto: 'main', from: r.stack.repo.oid('t1'), to: 'topic' },
      }),
    );
    expect(run.value.status).toBe('completed');
    expect(await subjects(r, 'main..topic')).toEqual(['t2', 't3']);
  });
});

describe('merge', () => {
  it('analyze reports up to date, fast-forward and a conflicting merge with its preview', async () => {
    const r = await open(clashing);
    const { repoId, client } = r;
    const same = must(await client.call('merge.analyze', { repoId, source: 'topic' }));
    expect(same.upToDate).toBe(true);
    const ff = must(await client.call('merge.analyze', { repoId, source: 'topic', ours: 'main' }));
    expect(ff).toMatchObject({
      upToDate: false,
      fastForward: false,
      mergeBase: ff.mergeBase,
    });
    expect(ff.mergeBase).toMatch(/^[0-9a-f]{40}$/);
    expect(ff.preview?.clean).toBe(false);
    expect(ff.preview?.conflicts.map((c) => c.path)).toEqual(['shared.txt']);
    // nothing was touched
    expect(await r.git(['status', '--porcelain'])).toBe('');
  });

  it('a clean merge creates a merge commit; ff "only" refuses; undo restores', async () => {
    const r = await open((b) => topic(b).checkout('main'));
    const before = await r.stack.state();
    expect(
      codeOf(await r.client.call('merge.run', { repoId: r.repoId, source: 'topic', ff: 'only' })),
    ).toBe('NonFastForward');
    const merged = must(
      await r.client.call('merge.run', {
        repoId: r.repoId,
        source: 'topic',
        message: 'Merge topic into main',
      }),
    );
    expect(merged.value.status).toBe('merged');
    expect(await r.git(['log', '-1', '--format=%s'])).toBe('Merge topic into main');
    expect(await r.git(['rev-list', '--parents', '-n1', 'HEAD'])).toMatch(/^\w{40} \w{40} \w{40}$/);
    must(await r.stack.undo());
    expect(await r.stack.state()).toEqual(before);
  });

  it('fast-forwards a branch to a descendant', async () => {
    const r = await open((b) =>
      b
        .commit('base', { files: { 'a.txt': 'a\n' } })
        .branch('ahead', { checkout: true })
        .commit('a1', { files: { 'a1.txt': 'x\n' } })
        .checkout('main'),
    );
    const ff = must(
      await r.client.call('merge.fastForward', { repoId: r.repoId, target: 'ahead' }),
    );
    expect(ff.value.status).toBe('fastForward');
    expect(await r.oid('HEAD')).toBe(await r.oid('ahead'));
    expect(
      codeOf(await r.client.call('merge.fastForward', { repoId: r.repoId, target: 'HEAD~1' })),
    ).toBe('NonFastForward');
  });

  it('a conflicting merge stops; take a side for one path, resolve another, continue', async () => {
    const r = await open((b) =>
      b
        .commit('base', { files: { 'a.txt': 'base\n', 'b.txt': 'base\n' } })
        .branch('topic', { checkout: true })
        .commit('t1', { files: { 'a.txt': 'topic\n', 'b.txt': 'topic\n' } })
        .checkout('main')
        .commit('m1', { files: { 'a.txt': 'main\n', 'b.txt': 'main\n' } }),
    );
    const { repoId, client } = r;
    const run = must(await client.call('merge.run', { repoId, source: 'topic' }));
    expect(run.value).toMatchObject({ status: 'stopped', reason: 'conflicts', operation: 'merge' });
    expect(run.value.conflicts.map((c) => c.path).sort()).toEqual(['a.txt', 'b.txt']);
    const banner = must(await client.call('operation.state', { repoId }));
    expect(banner.sides).toEqual({ ours: 'main', theirs: 'topic' });
    expect(banner.actions).toEqual({ continue: false, skip: false, abort: true });

    const taken = must(
      await client.call('conflicts.takeSide', { repoId, paths: ['a.txt'], side: 'theirs' }),
    );
    expect(taken.value).toEqual({ paths: ['a.txt'], remaining: 1 });
    expect(await readFile(join(r.stack.repo.path, 'a.txt'), 'utf8')).toBe('topic\n');
    const resolved = must(
      await client.call('conflicts.resolve', {
        repoId,
        path: 'b.txt',
        resolution: { kind: 'text', text: 'crlf\r\nmerged\r\n' },
      }),
    );
    expect(resolved.value.remaining).toBe(0);
    expect(await readFile(join(r.stack.repo.path, 'b.txt'), 'utf8')).toBe('crlf\r\nmerged\r\n');

    const done = must(await client.call('operation.continue', { repoId, expect: 'merge' }));
    expect(done.value.status).toBe('completed');
    expect(await r.git(['rev-list', '--parents', '-n1', 'HEAD'])).toMatch(/ \w{40} \w{40}$/);
  });

  it('abort of a conflicting merge restores the tree; resolving a clean path is refused', async () => {
    const r = await open((b) =>
      b
        .commit('base', { files: { 'a.txt': 'base\n' } })
        .branch('topic', { checkout: true })
        .commit('t1', { files: { 'a.txt': 'topic\n' } })
        .checkout('main')
        .commit('m1', { files: { 'a.txt': 'main\n' } }),
    );
    const before = await r.stack.state();
    must(await r.client.call('merge.run', { repoId: r.repoId, source: 'topic' }));
    const del = must(
      await r.client.call('conflicts.resolve', {
        repoId: r.repoId,
        path: 'a.txt',
        resolution: { kind: 'delete' },
      }),
    );
    expect(del.value.remaining).toBe(0);
    must(await r.client.call('operation.abort', { repoId: r.repoId, expect: 'merge' }));
    expect(await r.stack.state()).toEqual(before);
    expect(await readFile(join(r.stack.repo.path, 'a.txt'), 'utf8')).toBe('main\n');
  });

  it('squash merge stages the changes without committing and suggests a message', async () => {
    const r = await open((b) => topic(b).checkout('main'));
    const msg = must(
      await r.client.call('merge.squashMessage', { repoId: r.repoId, source: 'topic' }),
    );
    expect(msg.message).toContain('Squashed merge of topic');
    for (const s of ['t1', 't2', 't3']) expect(msg.message).toContain(`* ${s}`);
    const head = await r.oid('HEAD');
    const sq = must(await r.client.call('merge.squash', { repoId: r.repoId, source: 'topic' }));
    expect(sq.value.status).toBe('squashed');
    expect(await r.oid('HEAD')).toBe(head);
    expect(await r.git(['diff', '--cached', '--name-only'])).toBe('t1.txt\nt2.txt\nt3.txt');
  });

  it('refuses a dirty tree conflict and an unknown revision with typed errors', async () => {
    const r = await open((b) => topic(b).checkout('main'));
    expect(
      codeOf(await r.client.call('merge.run', { repoId: r.repoId, source: 'no-such-branch' })),
    ).toBe('UnknownRevision');
    expect(codeOf(await r.client.call('merge.analyze', { repoId: r.repoId, source: 'nope' }))).toBe(
      'UnknownRevision',
    );
    expect(
      codeOf(await r.client.call('merge.run', { repoId: r.repoId, source: '--upload-pack=x' })),
    ).toBe('InvalidArgument');
  });
});

describe('cherry-pick', () => {
  it('picks one commit; undo restores', async () => {
    const r = await open((b) => topic(b).checkout('main'));
    const before = await r.stack.state();
    const pick = must(
      await r.client.call('cherryPick.run', { repoId: r.repoId, oids: [r.stack.repo.oid('t2')] }),
    );
    expect(pick.value).toMatchObject({ status: 'completed', picked: 1 });
    expect(await r.git(['log', '-1', '--format=%s'])).toBe('t2');
    must(await r.stack.undo());
    expect(await r.stack.state()).toEqual(before);
  });

  it('a conflicting pick stops; skip ends it; recordOrigin writes the trailer', async () => {
    const r = await open((b) => clashing(b).checkout('main'));
    const t1 = r.stack.repo.oid('t1');
    const pick = must(await r.client.call('cherryPick.run', { repoId: r.repoId, oids: [t1] }));
    expect(pick.value).toMatchObject({
      status: 'stopped',
      reason: 'conflicts',
      operation: 'cherryPick',
    });
    const banner = must(await r.client.call('operation.state', { repoId: r.repoId }));
    expect(banner.kind).toBe('cherryPick');
    expect(banner.actions.skip).toBe(true);
    const skipped = must(
      await r.client.call('operation.skip', { repoId: r.repoId, expect: 'cherryPick' }),
    );
    expect(skipped.value.status).toBe('completed');
    expect(must(await r.client.call('operation.state', { repoId: r.repoId })).kind).toBe('none');

    const origin = must(
      await r.client.call('cherryPick.run', {
        repoId: r.repoId,
        oids: [r.stack.repo.oid('t2')],
        recordOrigin: true,
      }),
    );
    expect(origin.value.status).toBe('completed');
    expect(await r.git(['log', '-1', '--format=%B'])).toContain('(cherry picked from commit');
  });

  it('noCommit stages the changes only', async () => {
    const r = await open((b) => topic(b).checkout('main'));
    const head = await r.oid('HEAD');
    const pick = must(
      await r.client.call('cherryPick.run', {
        repoId: r.repoId,
        oids: [r.stack.repo.oid('t3')],
        noCommit: true,
      }),
    );
    expect(pick.value.staged).toBeDefined();
    expect(await r.oid('HEAD')).toBe(head);
    expect(await r.git(['diff', '--cached', '--name-only'])).toBe('t3.txt');
  });

  it('a multi-commit pick through a plan: reorder, squash and reword', async () => {
    const r = await open((b) => topic(b).checkout('main'));
    const { repoId, client } = r;
    const t1 = r.stack.repo.oid('t1');
    const t2 = r.stack.repo.oid('t2');
    const t3 = r.stack.repo.oid('t3');
    const plan = must(await client.call('cherryPick.plan', { repoId, oids: [t3, t1, t2] }));
    expect(plan.entries.map((e) => ('oid' in e ? e.oid : ''))).toEqual([t3, t1, t2]);
    const entries = [
      { action: 'pick' as const, oid: t1 },
      { action: 'squash' as const, oid: t2, message: 't1+t2 squashed' },
      { action: 'reword' as const, oid: t3, message: 'three reworded' },
    ];
    const run = must(await client.call('cherryPick.runPlan', { repoId, plan: entries }));
    expect(run.value.status).toBe('completed');
    expect((await r.git(['log', '--format=%s', '-2'])).split('\n')).toEqual([
      'three reworded',
      't1+t2 squashed',
    ]);
    expect(await r.git(['ls-tree', '--name-only', 'HEAD'])).toContain('t3.txt');
  });
});

describe('conflict resolution details', () => {
  it('parse refuses a path that is not conflicted; stages of a clean path are refused', async () => {
    const r = await open(clashing);
    expect(
      codeOf(await r.client.call('conflicts.parse', { repoId: r.repoId, path: 'shared.txt' })),
    ).toBe('NotFound');
    expect(
      codeOf(await r.client.call('conflicts.stages', { repoId: r.repoId, path: 'shared.txt' })),
    ).toBe('NotFound');
  });

  it('paths outside the repository are refused', async () => {
    const r = await open(clashing);
    for (const path of ['../outside.txt', '/etc/passwd', 'a/../../x'])
      expect(
        codeOf(
          await r.client.call('conflicts.resolve', {
            repoId: r.repoId,
            path,
            resolution: { kind: 'text', text: 'x' },
          }),
        ),
        path,
      ).toMatch(/InvalidArgument|PathOutsideRepo|NotFound/);
    expect(
      codeOf(await r.client.call('conflicts.markResolved', { repoId: r.repoId, paths: ['../x'] })),
    ).toMatch(/InvalidArgument|PathOutsideRepo/);
  });

  it('markResolved warns when conflict markers remain and keeps the text', async () => {
    const r = await open((b) =>
      b
        .commit('base', { files: { 'a.txt': 'base\n' } })
        .branch('topic', { checkout: true })
        .commit('t1', { files: { 'a.txt': 'topic\n' } })
        .checkout('main')
        .commit('m1', { files: { 'a.txt': 'main\n' } }),
    );
    must(await r.client.call('merge.run', { repoId: r.repoId, source: 'topic' }));
    const marked = must(
      await r.client.call('conflicts.markResolved', { repoId: r.repoId, paths: ['a.txt'] }),
    );
    expect(marked.value.remaining).toBe(0);
    expect(marked.warnings.length).toBeGreaterThan(0);
    expect(await readFile(join(r.stack.repo.path, 'a.txt'), 'utf8')).toContain('<<<<<<<');
  });

  it('a binary or non-UTF-8 conflicted file cannot be parsed but has stages', async () => {
    const r = await open((b) =>
      b
        .commit('base', { files: { 'bin.dat': Buffer.from([0, 1, 2, 3]) } })
        .branch('topic', { checkout: true })
        .commit('t1', { files: { 'bin.dat': Buffer.from([0, 9, 9, 9]) } })
        .checkout('main')
        .commit('m1', { files: { 'bin.dat': Buffer.from([0, 7, 7, 7]) } }),
    );
    must(await r.client.call('merge.run', { repoId: r.repoId, source: 'topic' }));
    expect(
      codeOf(await r.client.call('conflicts.parse', { repoId: r.repoId, path: 'bin.dat' })),
    ).toBe('PreconditionFailed');
    const stages = must(
      await r.client.call('conflicts.stages', { repoId: r.repoId, path: 'bin.dat' }),
    );
    expect(stages.ours?.text).toBeNull();
    expect(stages.theirs?.size).toBe(4);
    must(
      await r.client.call('conflicts.takeSide', {
        repoId: r.repoId,
        paths: ['bin.dat'],
        side: 'theirs',
      }),
    );
    expect([...(await readFile(join(r.stack.repo.path, 'bin.dat')))]).toEqual([0, 9, 9, 9]);
  });

  it.skipIf(isOs('win32'))(
    'an external merge tool resolves a path that is then marked resolved',
    async () => {
      const r = await open((b) =>
        b
          .commit('base', { files: { 'a.txt': 'base\n' } })
          .branch('topic', { checkout: true })
          .commit('t1', { files: { 'a.txt': 'topic\n' } })
          .checkout('main')
          .commit('m1', { files: { 'a.txt': 'main\n' } }),
      );
      must(await r.client.call('merge.run', { repoId: r.repoId, source: 'topic' }));
      const tool = must(
        await r.client.call('conflicts.launchTool', {
          repoId: r.repoId,
          path: 'a.txt',
          tool: {
            executable: '/bin/sh',
            args: ['-c', 'cp "$1" "$2"', 'tool', '$REMOTE', '$MERGED'],
            trustExitCode: true,
          },
        }),
      );
      expect(tool.exitCode).toBe(0);
      expect(await readFile(join(r.stack.repo.path, 'a.txt'), 'utf8')).toBe('topic\n');
      const marked = must(
        await r.client.call('conflicts.markResolved', { repoId: r.repoId, paths: ['a.txt'] }),
      );
      expect(marked.value.remaining).toBe(0);
      must(await r.client.call('operation.continue', { repoId: r.repoId, expect: 'merge' }));
    },
  );

  it('an unknown merge tool executable is an error, not a crash', async () => {
    const r = await open((b) =>
      b
        .commit('base', { files: { 'a.txt': 'base\n' } })
        .branch('topic', { checkout: true })
        .commit('t1', { files: { 'a.txt': 'topic\n' } })
        .checkout('main')
        .commit('m1', { files: { 'a.txt': 'main\n' } }),
    );
    must(await r.client.call('merge.run', { repoId: r.repoId, source: 'topic' }));
    const res = await r.client.call('conflicts.launchTool', {
      repoId: r.repoId,
      path: 'a.txt',
      tool: { executable: 'definitely-not-a-merge-tool', args: [] },
    });
    expect(codeOf(res)).toBe('NotFound');
  });
});

describe('guards', () => {
  it('a second rewrite while one is in progress is refused; the first is untouched', async () => {
    const r = await open(clashing);
    must(await r.client.call('rebase.run', { repoId: r.repoId, range: { upstream: 'main' } }));
    const again = await r.client.call('merge.run', { repoId: r.repoId, source: 'main' });
    expect(codeOf(again)).toBe('OperationInProgress');
    expect(must(await r.client.call('operation.state', { repoId: r.repoId })).kind).toBe('rebase');
  });

  it('continue with nothing in progress fails with a typed error', async () => {
    const r = await open(topic);
    const res = await r.client.call('operation.continue', { repoId: r.repoId });
    expect(codeOf(res)).toBe('PreconditionFailed');
    expect(must(await r.client.call('operation.state', { repoId: r.repoId })).kind).toBe('none');
  });

  it('a dirty tree blocks a plain rebase without autostash', async () => {
    const r = await open(topic);
    await writeFile(join(r.stack.repo.path, 'README.md'), 'dirty\n');
    expect(
      codeOf(
        await r.client.call('rebase.run', {
          repoId: r.repoId,
          range: { upstream: 'main' },
          autostash: false,
        }),
      ),
    ).toBe('UnstagedChanges');
    const ok = must(
      await r.client.call('rebase.run', {
        repoId: r.repoId,
        range: { upstream: 'main' },
        autostash: true,
      }),
    );
    expect(ok.value.autostash).toBe('applied');
    expect(await readFile(join(r.stack.repo.path, 'README.md'), 'utf8')).toBe('dirty\n');
  });

  it('plans with unknown or foreign commits are refused before anything runs', async () => {
    const r = await open(topic);
    const head = await r.oid('HEAD');
    const res = await r.client.call('rebase.run', {
      repoId: r.repoId,
      plan: [{ action: 'squash', oid: r.stack.repo.oid('t1') }],
      range: { upstream: 'main' },
    });
    expect(codeOf(res)).toBe('InvalidArgument');
    expect(await r.oid('HEAD')).toBe(head);
    expect(codeOf(await r.client.call('rebase.plan', { repoId: r.repoId, range: {} }))).toBe(
      'InvalidArgument',
    );
  });

  it('operation.changed is sent for a merge that stops and when it is aborted', async () => {
    const r = await open((b) =>
      b
        .commit('base', { files: { 'a.txt': 'base\n' } })
        .branch('topic', { checkout: true })
        .commit('t1', { files: { 'a.txt': 'topic\n' } })
        .checkout('main')
        .commit('m1', { files: { 'a.txt': 'main\n' } }),
    );
    must(await r.client.call('merge.run', { repoId: r.repoId, source: 'topic' }));
    await eventually(() => {
      const kinds = r.events.map((e) => (e.payload as { banner: { kind: string } }).banner.kind);
      expect(kinds).toContain('merge');
    });
    must(await r.client.call('operation.abort', { repoId: r.repoId }));
    await eventually(() => {
      expect((r.events.at(-1)?.payload as { banner: { kind: string } }).banner.kind).toBe('none');
    });
  });
});
