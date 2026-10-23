// The main process's RepoService against the real core and real git (isolated environment).
import { mkdtemp, rm, writeFile } from 'node:fs/promises';
import { cpus, tmpdir } from 'node:os';
import { isAbsolute, join } from 'node:path';

import { NodeEnv } from '@git-averse/adapter-node';
import {
  makeIsolatedGitEnv,
  RepoFixture,
  scenarios,
  type IsolatedGitEnv,
  type Repo,
} from '@git-averse/git-fixtures';
import { createCore, type Core } from '@git-averse/host-node';
import { eventually } from '@git-averse/testing';
import { afterAll, afterEach, beforeAll, describe, expect, it } from 'vitest';

import { RepoService, type CoreClient } from './service.js';

import type { BridgeResult, RepoSnapshot } from '../../shared/bridge.js';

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

function must<T>(r: BridgeResult<T>): T {
  if (!r.ok) throw new Error(`expected ok, got ${r.error.code}: ${r.error.message}`);
  return r.value;
}

async function boot(): Promise<{ service: RepoService; core: Core }> {
  const appDataDir = await mkdtemp(join(tmpdir(), 'ga-desktop-data-'));
  const created = await createCore({
    env: new NodeEnv('git-averse', {
      platform: process.platform,
      env: iso.env,
      homedir: iso.home,
      tmpdir: tmpdir(),
      cpuCount: Math.max(1, cpus().length),
    }),
    ...(isAbsolute(iso.git) ? { gitPath: iso.git } : {}),
    appDataDir,
    logLevel: 'error',
    sinks: [],
  });
  if (!created.ok) throw new Error(created.error.message.fallback);
  const core = created.value;
  cleanup.push(async () => {
    await core.dispose();
    await rm(appDataDir, { recursive: true, force: true });
  });
  // createCore serves every HostMethods group on its client.
  return { service: new RepoService(core.client as unknown as CoreClient), core };
}

async function repoOf(b: { build(): Promise<Repo> }): Promise<Repo> {
  const repo = await b.build();
  cleanup.push(() => repo.dispose());
  return repo;
}

const laneOf = (s: RepoSnapshot, name: string): number => s.lanes.findIndex((l) => l.name === name);

describe('RepoService', () => {
  it('opens a repository: lanes, commits, head, recents', async () => {
    const repo = await repoOf(scenarios.basic(RepoFixture.in(iso)));
    const { service } = await boot();
    const snap = must(await service.open(repo.path));
    expect(snap.path).toBe(repo.path);
    expect(snap.headName).toBe('main');
    expect(snap.commits.map((c) => c.msg)).toEqual(['a', 'b', 'c']);
    expect(snap.lanes[snap.head]?.name).toBe('main');
    // feature points at b, which main owns: it is a pill on b.
    expect(snap.refs).toEqual([{ name: 'feature', at: repo.oid('b') }]);
    expect(snap.wip).toEqual([]);
    const recents = must(await service.recents());
    expect(recents.map((r) => r.path)).toContain(repo.path);
  });

  it('refuses relative paths and non-repositories', async () => {
    const { service } = await boot();
    expect((await service.open('relative/dir')).ok).toBe(false);
    const empty = await mkdtemp(join(tmpdir(), 'ga-not-a-repo-'));
    cleanup.push(() => rm(empty, { recursive: true, force: true }));
    const r = await service.open(empty);
    expect(r.ok).toBe(false);
  });

  it('stages, commits, and undoes the commit', async () => {
    const repo = await repoOf(scenarios.basic(RepoFixture.in(iso)));
    const { service } = await boot();
    const { repoId } = must(await service.open(repo.path));
    // Let the watchers start, then change files; the core sees them through its watcher.
    await new Promise((r) => setTimeout(r, 300));
    await writeFile(join(repo.path, 'README.md'), 'changed\n');
    await writeFile(join(repo.path, 'new file.txt'), 'brand new\n');

    let snap = must(await service.snapshot(repoId));
    await eventually(
      async () => {
        snap = must(await service.snapshot(repoId));
        return snap.wip.length === 2;
      },
      { timeoutMs: 15_000, intervalMs: 100 },
    );
    expect(snap.wip).toEqual([
      { p: 'README.md', s: 'M', st: 'u' },
      { p: 'new file.txt', s: 'A', st: 'u' },
    ]);

    // Untracked files show their content as an all-added diff.
    const untracked = must(await service.diff(repoId, { kind: 'unstaged' }, 'new file.txt'));
    expect(untracked.hunks[0]?.lines).toEqual([['+', null, 1, 'brand new']]);
    const unstaged = must(await service.diff(repoId, { kind: 'unstaged' }, 'README.md'));
    expect(unstaged.hunks[0]?.lines.map((l) => l[0] + l[3])).toEqual(['-hello world', '+changed']);

    snap = must(await service.run(repoId, { type: 'stage', paths: 'all' })).snapshot;
    expect(snap.wip.every((f) => f.st === 's')).toBe(true);
    const staged = must(await service.diff(repoId, { kind: 'staged' }, 'README.md'));
    expect(staged.hunks).toHaveLength(1);

    const out = must(
      await service.run(repoId, {
        type: 'commit',
        message: 'Update readme',
        amend: false,
        noVerify: false,
      }),
    );
    expect(out.snapshot.wip).toEqual([]);
    expect(out.snapshot.commits[out.snapshot.commits.length - 1]?.msg).toBe('Update readme');
    expect(out.snapshot.journal.at(-1)?.undone).toBe(false);

    const undone = must(await service.run(repoId, { type: 'undo' })).snapshot;
    expect(undone.commits.map((c) => c.msg)).toEqual(['a', 'b', 'c']);
    expect(undone.wip.length).toBeGreaterThan(0);
    const redone = must(await service.run(repoId, { type: 'redo' })).snapshot;
    expect(redone.commits.at(-1)?.msg).toBe('Update readme');
  });

  it('commit details, churn and commit diffs', async () => {
    const repo = await repoOf(scenarios.basic(RepoFixture.in(iso)));
    const { service } = await boot();
    const { repoId } = must(await service.open(repo.path));
    const d = must(await service.details(repoId, repo.oid('a')));
    expect(d.files.map((f) => f.p).sort()).toEqual(['README.md', 'src/index.ts']);
    expect(d.churn).toEqual({ add: 2, del: 0, files: 2 });
    const churn = must(await service.churn(repoId, [repo.oid('a'), repo.oid('b')]));
    expect(churn[repo.oid('b')]).toEqual({ add: 1, del: 1, files: 1 });
    const diff = must(
      await service.diff(repoId, { kind: 'commit', oid: repo.oid('b') }, 'README.md'),
    );
    expect(diff.hunks[0]?.h).toMatch(/^@@ -1,1 \+1,1 @@/);
  });

  it('branches: create, checkout, stash and pop', async () => {
    const repo = await repoOf(scenarios.basic(RepoFixture.in(iso)));
    const { service } = await boot();
    const { repoId } = must(await service.open(repo.path));
    let snap = must(
      await service.run(repoId, {
        type: 'createBranch',
        name: 'topic',
        at: repo.oid('c'),
        checkout: true,
      }),
    ).snapshot;
    expect(snap.headName).toBe('topic');
    await new Promise((r) => setTimeout(r, 300));
    await writeFile(join(repo.path, 'README.md'), 'stash me\n');
    await eventually(async () => must(await service.snapshot(repoId)).wip.length === 1, {
      timeoutMs: 15_000,
      intervalMs: 100,
    });
    snap = must(await service.run(repoId, { type: 'stashPush', message: 'parked' })).snapshot;
    expect(snap.wip).toEqual([]);
    expect(snap.stashes[0]?.msg).toContain('parked');
    snap = must(await service.run(repoId, { type: 'checkout', target: 'feature' })).snapshot;
    expect(snap.headName).toBe('feature');
    expect(snap.lanes[snap.head]?.name).toBe('feature');
    snap = must(await service.run(repoId, { type: 'stashPop', index: 0 })).snapshot;
    expect(snap.wip.map((f) => f.p)).toEqual(['README.md']);
    expect(laneOf(snap, 'feature')).toBe(snap.head);
  });

  it('reports failures as readable messages', async () => {
    const repo = await repoOf(scenarios.basic(RepoFixture.in(iso)));
    const { service } = await boot();
    const { repoId } = must(await service.open(repo.path));
    const r = await service.run(repoId, { type: 'checkout', target: 'no-such-branch' });
    expect(r.ok).toBe(false);
    if (!r.ok) expect(r.error.message.length).toBeGreaterThan(0);
  });

  it('merge with conflicts reports them; abort restores the branch', async () => {
    const repo = await repoOf(scenarios.conflict(RepoFixture.in(iso)));
    const { service } = await boot();
    const snap = must(await service.open(repo.path));
    const other = snap.lanes.find((l) => l.name !== snap.headName && l.kind === 'local');
    expect(other).toBeDefined();
    const merged = await service.run(snap.repoId, { type: 'merge', source: other?.name ?? '' });
    // A conflicting merge either stops with conflicts or is reported as a conflict error.
    if (merged.ok) {
      expect(merged.value.conflicts).toBe(true);
      expect(merged.value.snapshot.operation.kind).toBe('merge');
    }
    const status = must(await service.snapshot(snap.repoId));
    if (status.operation.kind === 'merge') {
      const aborted = must(await service.run(snap.repoId, { type: 'abort' })).snapshot;
      expect(aborted.operation.kind).toBe('none');
      expect(aborted.conflicted).toEqual([]);
    }
  });
});
