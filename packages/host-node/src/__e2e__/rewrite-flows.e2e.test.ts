/**
 * End-to-end (Round 2, 0.4): merge, rebase, cherry-pick and conflict resolution through
 * `createCore` as the UI drives them, over both transports, on real repositories.
 *
 * The conflict editor flow is the UI's: read the conflicted working file (`files.read`), parse it
 * with the domain conflict model (M-30), resolve chunks on the client, send the assembled text
 * (`conflicts.resolve`) and continue. Every operation is undone through `undo.undo`.
 */
import { readFile } from 'node:fs/promises';
import { join } from 'node:path';

import { afterAll, afterEach, beforeAll, describe, expect, it } from 'vitest';

import { Resolve, assembleResult, parseConflicts } from '@git-averse/domain';
import {
  RepoFixture,
  makeIsolatedGitEnv,
  type IsolatedGitEnv,
  type Repo,
  type RepoFixtureBuilder,
} from '@git-averse/git-fixtures';
import { eventually } from '@git-averse/testing';

import {
  bootFeatureCore,
  codeOf,
  ok,
  transportKinds,
  type FeatureCore,
  type TransportKind,
} from '../__fixtures__/features.js';

let iso: IsolatedGitEnv;
const cleanup: (() => Promise<void>)[] = [];

beforeAll(async () => {
  iso = await makeIsolatedGitEnv();
});
afterEach(async () => {
  for (const fn of cleanup.splice(0).reverse()) await fn();
});
afterAll(async () => {
  await iso.dispose();
});

const dec = new TextDecoder();

interface Setup {
  readonly f: FeatureCore;
  readonly repo: Repo;
  readonly repoId: string;
  git(args: readonly string[]): Promise<string>;
  /** Branch tips and HEAD (what undo must restore), without the core's own refs. */
  tips(): Promise<Record<string, string>>;
}

async function setup(
  kind: TransportKind,
  build: (b: RepoFixtureBuilder) => RepoFixtureBuilder,
): Promise<Setup> {
  const repo = await build(RepoFixture.in(iso)).build();
  cleanup.push(() => repo.dispose());
  const f = await bootFeatureCore(iso, kind, { events: ['operation.changed'] });
  cleanup.push(() => f.dispose());
  const git = async (args: readonly string[]): Promise<string> =>
    dec.decode((await repo.git(args)).stdout).trim();
  return {
    f,
    repo,
    repoId: await f.open(repo.path),
    git,
    tips: async () => {
      const s = await repo.state();
      const out: Record<string, string> = { HEAD: await git(['rev-parse', 'HEAD']) };
      for (const [k, v] of Object.entries(s.refs)) if (k.startsWith('refs/heads/')) out[k] = v;
      return out;
    },
  };
}

/** main: base, m1; topic (from base): t1..t4 on separate files. */
const topic = (b: RepoFixtureBuilder): RepoFixtureBuilder =>
  b
    .commit('base', { files: { 'README.md': 'readme\n' } })
    .branch('topic', { checkout: true })
    .commit('t1', { files: { 't1.txt': 'one\n' } })
    .commit('t2', { files: { 't2.txt': 'two\n' } })
    .commit('t3', { files: { 't3.txt': 'three\n' } })
    .commit('t4', { files: { 't4.txt': 'four\n' } })
    .checkout('main')
    .commit('m1', { files: { 'm1.txt': 'main\n' } });

/** topic and main change the same lines of shared.txt (two conflict chunks). */
const clashing = (b: RepoFixtureBuilder): RepoFixtureBuilder =>
  b
    .commit('base', { files: { 'shared.txt': 'a\nk1\nk2\nk3\nk4\nk5\nb\n', 'clean.txt': 'c\n' } })
    .branch('topic', { checkout: true })
    .commit('t1', { files: { 'shared.txt': 'A-topic\nk1\nk2\nk3\nk4\nk5\nB-topic\n' } })
    .checkout('main')
    .commit('m1', { files: { 'shared.txt': 'A-main\nk1\nk2\nk3\nk4\nk5\nB-main\n' } });

const subjects = async (s: Setup, range: string): Promise<string[]> =>
  (await s.git(['log', '--reverse', '--format=%s', range])).split('\n').filter((l) => l !== '');

describe.each(transportKinds)('rewrite flows through createCore over %s', (kind) => {
  it('a clean merge creates a merge commit; undo and redo through the API', async () => {
    const s = await setup(kind, topic);
    const before = await s.tips();
    const run = ok(
      await s.f.client.call('merge.run', { repoId: s.repoId, source: 'topic', ff: 'no' }),
    );
    expect(run.value.status).not.toBe('stopped');
    expect(await s.git(['rev-list', '--parents', '-n1', 'HEAD'])).toMatch(/^\w{40} \w{40} \w{40}$/);
    const merged = await s.tips();

    ok(await s.f.client.call('undo.undo', { repoId: s.repoId }));
    expect(await s.tips()).toEqual(before);
    ok(await s.f.client.call('undo.redo', { repoId: s.repoId }));
    expect(await s.tips()).toEqual(merged);
  });

  it('a conflicting merge: conflict model read -> resolve -> continue -> undo', async () => {
    const s = await setup(kind, clashing);
    const before = await s.tips();
    const { client } = s.f;

    const run = ok(await client.call('merge.run', { repoId: s.repoId, source: 'topic' }));
    expect(run.value).toMatchObject({ status: 'stopped', reason: 'conflicts', operation: 'merge' });
    const banner = ok(await client.call('operation.state', { repoId: s.repoId }));
    expect(banner.kind).toBe('merge');
    expect(banner.conflicts.map((c) => c.path)).toEqual(['shared.txt']);
    // The banner also arrives as an event (the UI's in-progress bar).
    await eventually(() =>
      s.f.events.some((e) => (e.payload as { banner: { kind: string } }).banner.kind === 'merge'),
    );

    // The server's parsed view and the client's own parse of the working file agree.
    const parsed = ok(
      await client.call('conflicts.parse', { repoId: s.repoId, path: 'shared.txt' }),
    );
    expect(parsed.segments.filter((x) => x.kind === 'conflict')).toHaveLength(2);
    const file = ok(await client.call('files.read', { repoId: s.repoId, path: 'shared.txt' }));
    const model = parseConflicts(file.content);
    if (!model.ok) throw new Error(model.error.message.fallback);
    expect(model.value.chunks).toHaveLength(2);

    // Resolve on the client: first chunk both sides (ours first), second chunk theirs.
    const both = Resolve.takeBoth(model.value, 'ours-first', 0);
    if (!both.ok) throw new Error(both.error.message.fallback);
    const theirs = Resolve.takeTheirs(both.value, 1);
    if (!theirs.ok) throw new Error(theirs.error.message.fallback);
    const text = assembleResult(theirs.value);
    if (!text.ok) throw new Error(text.error.message.fallback);
    expect(text.value).toBe('A-main\nA-topic\nk1\nk2\nk3\nk4\nk5\nB-topic\n');

    // Continue is refused while a path is still conflicted.
    const early = await client.call('operation.continue', { repoId: s.repoId, expect: 'merge' });
    expect(codeOf(early)).not.toBe('');
    const resolved = ok(
      await client.call('conflicts.resolve', {
        repoId: s.repoId,
        path: 'shared.txt',
        resolution: { kind: 'text', text: text.value },
      }),
    );
    expect(resolved.value).toEqual({ paths: ['shared.txt'], remaining: 0 });
    const done = ok(await client.call('operation.continue', { repoId: s.repoId, expect: 'merge' }));
    expect(done.value.status).toBe('completed');
    expect(await readFile(join(s.repo.path, 'shared.txt'), 'utf8')).toBe(text.value);
    expect(await s.git(['rev-list', '--parents', '-n1', 'HEAD'])).toMatch(/ \w{40} \w{40}$/);
    expect(ok(await client.call('operation.state', { repoId: s.repoId })).kind).toBe('none');

    ok(await client.call('undo.undo', { repoId: s.repoId }));
    expect(await s.tips()).toEqual(before);
    expect(await s.git(['status', '--porcelain'])).toBe('');
  });

  it('interactive rebase plan: reorder, squash, reword and drop; undo restores the branch', async () => {
    const s = await setup(kind, (b) => topic(b).checkout('topic'));
    const before = await s.tips();
    const { client } = s.f;
    const [t1, t2, t3, t4] = ['t1', 't2', 't3', 't4'].map((l) => s.repo.oid(l));
    if (t1 === undefined || t2 === undefined || t3 === undefined || t4 === undefined) {
      throw new Error('fixture');
    }

    const plan = ok(
      await client.call('rebase.plan', { repoId: s.repoId, range: { upstream: 'main' } }),
    );
    expect(plan.entries.map((e) => ('oid' in e ? e.oid : e.action))).toEqual([t1, t2, t3, t4]);
    const entries = [
      { action: 'reword' as const, oid: t3, message: 'three, reworded' },
      { action: 'pick' as const, oid: t1 },
      { action: 'squash' as const, oid: t2, message: 'one and two' },
      { action: 'drop' as const, oid: t4 },
    ];
    const todo = ok(await client.call('rebase.todo', { entries }));
    expect(todo.plain).toBe(false);

    const run = ok(
      await client.call('rebase.run', {
        repoId: s.repoId,
        plan: entries,
        range: { upstream: 'main' },
      }),
    );
    expect(run.value.status).toBe('completed');
    expect(await subjects(s, 'main..topic')).toEqual(['three, reworded', 'one and two']);
    const tree = await s.git(['ls-tree', '--name-only', 'topic']);
    expect(tree.split('\n')).toEqual(
      expect.arrayContaining(['m1.txt', 't1.txt', 't2.txt', 't3.txt']),
    );
    expect(tree).not.toContain('t4.txt');

    ok(await client.call('undo.undo', { repoId: s.repoId }));
    expect(await s.tips()).toEqual(before);
  });

  it('an interactive rebase that stops on a conflict is aborted back to where it started', async () => {
    const s = await setup(kind, (b) =>
      clashing(b)
        .checkout('topic')
        .commit('t2', { files: { 'other.txt': 'other\n' } }),
    );
    const before = await s.tips();
    const { client } = s.f;
    const plan = ok(
      await client.call('rebase.plan', { repoId: s.repoId, range: { upstream: 'main' } }),
    );
    const entries = plan.entries.map((e) =>
      'oid' in e && e.oid === s.repo.oid('t2')
        ? { ...e, action: 'reword' as const, message: 'never applied' }
        : e,
    );
    const run = ok(
      await client.call('rebase.run', {
        repoId: s.repoId,
        plan: entries,
        range: { upstream: 'main' },
      }),
    );
    expect(run.value).toMatchObject({ status: 'stopped', reason: 'conflicts' });
    expect(ok(await client.call('operation.state', { repoId: s.repoId })).kind).toBe('rebase');

    ok(await client.call('operation.abort', { repoId: s.repoId, expect: 'rebase' }));
    expect(ok(await client.call('operation.state', { repoId: s.repoId })).kind).toBe('none');
    expect(await s.tips()).toEqual(before);
    expect(await s.git(['status', '--porcelain'])).toBe('');
  });

  it('a plain rebase and a cherry-pick, each undone', async () => {
    const s = await setup(kind, (b) => topic(b).checkout('topic'));
    const { client } = s.f;
    const before = await s.tips();
    ok(await client.call('rebase.run', { repoId: s.repoId, range: { upstream: 'main' } }));
    expect(await s.git(['merge-base', 'main', 'topic'])).toBe(await s.git(['rev-parse', 'main']));
    ok(await client.call('undo.undo', { repoId: s.repoId }));
    expect(await s.tips()).toEqual(before);

    await s.git(['checkout', '-q', 'main']);
    const onMain = await s.tips();
    const picked = ok(
      await client.call('cherryPick.run', { repoId: s.repoId, oids: [s.repo.oid('t2')] }),
    );
    expect(picked.value.status).toBe('completed');
    expect(await s.git(['log', '-1', '--format=%s'])).toBe('t2');
    expect(await readFile(join(s.repo.path, 't2.txt'), 'utf8')).toBe('two\n');
    ok(await client.call('undo.undo', { repoId: s.repoId }));
    expect(await s.tips()).toEqual(onMain);
  });
});
