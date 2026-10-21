/**
 * Workspaces against real git: bulk fetch / pull over several repositories with local bare
 * remotes (partial failures included), WIP detection, synced folders and `.code-workspace` files
 * on the real file system, relocation of a moved repository, cancellation.
 */
import { mkdir, readFile, rename, rm, writeFile } from 'node:fs/promises';
import { join } from 'node:path';

import { afterAll, afterEach, beforeAll, describe, expect, it, vi } from 'vitest';

import { makeIsolatedGitEnv, type IsolatedGitEnv, type Repo } from '@git-averse/git-fixtures';
import type { Result } from '@git-averse/kernel';

import { openWorkspaceStack, type WorkspaceStack } from './__fixtures__/stack.js';

let env: IsolatedGitEnv;
beforeAll(async () => {
  env = await makeIsolatedGitEnv();
});
afterAll(async () => {
  await env.dispose();
});

const stacks: WorkspaceStack[] = [];
afterEach(async () => {
  for (const s of stacks.splice(0)) await s.dispose();
});

async function open(count: number): Promise<WorkspaceStack> {
  const s = await openWorkspaceStack(env, count);
  stacks.push(s);
  return s;
}

function ok<T>(r: Result<T>): T {
  if (!r.ok) throw new Error(`expected Ok, got ${r.error.code}: ${r.error.message.fallback}`);
  return r.value;
}

async function workspaceOf(s: WorkspaceStack, name: string, repos: readonly Repo[]) {
  const ws = ok(await s.services.workspaces.create({ name }));
  for (const r of repos) ok(await s.services.workspaces.addRepo(ws.id, r.path));
  return ws;
}

const at = (s: WorkspaceStack, path: string): number => s.repos.findIndex((r) => r.path === path);

const rev = (s: WorkspaceStack, r: Repo, ref: string) =>
  s.git(r, ['rev-parse', '--verify', '-q', ref]).catch(() => '');

describe('bulk fetch', () => {
  it('fetches every repository of a workspace and leaves no session open', async () => {
    const s = await open(3);
    const [one, two, three] = s.repos as [Repo, Repo, Repo];
    const tipOne = await s.pushFromElsewhere(one, { 'x.txt': 'x\n' });
    const tipThree = await s.pushFromElsewhere(three, { 'y.txt': 'y\n' });
    const ws = await workspaceOf(s, 'all', s.repos);
    const journalLines = vi.spyOn(s.store, 'appendLine');
    const progress: string[] = [];
    const r = ok(
      await s.services.workspaces.bulk('fetch', ws.id, {
        concurrency: 2,
        onProgress: (e) => progress.push(`${e.state}:${e.repoId}`),
      }),
    );
    expect(r.items.map((i) => [at(s, i.path), i.status, i.updates])).toEqual([
      [0, 'ok', 1],
      [1, 'ok', 0],
      [2, 'ok', 1],
    ]);
    expect(await rev(s, one, 'refs/remotes/origin/main')).toBe(tipOne);
    expect(await rev(s, three, 'refs/remotes/origin/main')).toBe(tipThree);
    expect(await rev(s, two, 'refs/remotes/origin/main')).toBe(await rev(s, two, 'HEAD'));
    expect(progress).toHaveLength(6);
    expect(progress.filter((p) => p.startsWith('started:'))).toHaveLength(3);
    expect(s.registry.list()).toEqual([]);
    // Bulk fetches are not journaled by default; `record: true` journals them.
    expect(journalLines).not.toHaveBeenCalled();
    await s.pushFromElsewhere(two, { 'z.txt': 'z\n' });
    const recorded = ok(await s.services.workspaces.bulk('fetch', ws.id, { record: true }));
    expect(recorded.items.map((i) => i.updates)).toEqual([0, 1, 0]);
    expect(journalLines).toHaveBeenCalled();
  });

  it('shares sessions between a bulk fetch and the WIP view running at the same time', async () => {
    const s = await open(3);
    await s.repos[0]!.writeFile('one.txt', 'dirty\n');
    const ws = await workspaceOf(s, 'shared', s.repos);
    const [fetched, wip, lp] = await Promise.all([
      s.services.workspaces.bulk('fetch', ws.id, { concurrency: 1 }),
      s.services.wip.repos(ws.id, { includeClean: true }),
      s.services.launchpad.items(ws.id, { kinds: ['wip'] }),
    ]);
    expect(ok(fetched).items.map((i) => i.status)).toEqual(['ok', 'ok', 'ok']);
    expect(ok(wip).failures).toEqual([]);
    expect(ok(wip).repos).toHaveLength(3);
    expect(ok(lp).failures).toEqual([]);
    expect(ok(lp).items).toHaveLength(1);
    expect(s.registry.list()).toEqual([]);
  });

  it('reports a repository whose remote vanished and still fetches the others', async () => {
    const s = await open(3);
    const [, two] = s.repos as [Repo, Repo, Repo];
    await s.pushFromElsewhere(s.repos[0]!, { 'x.txt': 'x\n' });
    const bare = two.remotes['origin']!;
    await rm(bare, { recursive: true, force: true });
    const ws = await workspaceOf(s, 'mixed', s.repos);
    const r = ok(await s.services.workspaces.bulk('fetch', ws.id));
    expect(r.items.map((i) => i.status)).toEqual(['ok', 'failed', 'ok']);
    expect(r.items[1]?.error).toBeDefined();
    expect(r.summary).toMatchObject({ ok: 2, failed: 1 });
    expect(s.registry.list()).toEqual([]);
  });

  it('skips repositories whose folder moved away and aborts cleanly', async () => {
    const s = await open(2);
    const ws = await workspaceOf(s, 'gone', s.repos);
    const moved = s.repos[1]!;
    await rename(moved.path, `${moved.path}-moved`);
    try {
      const r = ok(await s.services.workspaces.bulk('fetch', ws.id));
      expect(r.items.map((i) => i.status)).toEqual(['ok', 'skipped']);
      expect(r.items[1]?.reason).toBe('missing');
      const c = new AbortController();
      c.abort();
      const aborted = await s.services.workspaces.bulk('fetch', ws.id, { signal: c.signal });
      expect(aborted.ok).toBe(false);
    } finally {
      await rename(`${moved.path}-moved`, moved.path);
    }
  });
});

describe('bulk pull', () => {
  it('fast-forwards repositories that are behind and skips the ones that cannot pull', async () => {
    const s = await open(3);
    const [one, two, three] = s.repos as [Repo, Repo, Repo];
    const tip = await s.pushFromElsewhere(one, { 'x.txt': 'x\n' });
    await s.git(two, ['checkout', '-q', '--detach']);
    await s.git(three, ['branch', '--unset-upstream']);
    const ws = await workspaceOf(s, 'pull', s.repos);
    const r = ok(await s.services.workspaces.bulk('pull', ws.id));
    expect(r.items[0]).toMatchObject({ status: 'ok', outcome: 'fastForward' });
    expect(await rev(s, one, 'HEAD')).toBe(tip);
    expect(r.items[1]).toMatchObject({ status: 'skipped', reason: 'detachedHead' });
    expect(r.items[2]).toMatchObject({ status: 'skipped', reason: 'noUpstream' });
    expect(s.registry.list()).toEqual([]);
  });
});

describe('bulk open', () => {
  it('opens the repositories as hidden sessions and keeps them', async () => {
    const s = await open(2);
    const ws = await workspaceOf(s, 'open', s.repos);
    const r = ok(await s.services.workspaces.bulk('open', ws.id));
    expect(r.items.map((i) => i.status)).toEqual(['ok', 'ok']);
    expect(s.registry.list().map((x) => x.visibility)).toEqual(['hidden', 'hidden']);
  });
});

describe('WIP view', () => {
  it('lists repositories with uncommitted changes', async () => {
    const s = await open(4);
    const [one, two, three] = s.repos as [Repo, Repo, Repo, Repo];
    await one.writeFile('one.txt', 'changed\n');
    await two.writeFile('new-staged.txt', 'n\n');
    await s.git(two, ['add', 'new-staged.txt']);
    await three.writeFile('untracked.txt', 'u\n');
    const ws = await workspaceOf(s, 'wip', s.repos);
    const r = ok(await s.services.wip.repos(ws.id));
    expect(
      r.repos.map((x) => [at(s, x.path), x.staged, x.unstaged, x.untracked, x.branch]),
    ).toEqual([
      [0, 0, 1, 0, 'main'],
      [1, 1, 0, 0, 'main'],
      [2, 0, 0, 1, 'main'],
    ]);
    expect(r.repos[0]?.upstream).toEqual({ ahead: 0, behind: 0 });
    const all = ok(await s.services.wip.repos(ws.id, { includeClean: true }));
    expect(all.repos).toHaveLength(4);
    expect(all.repos[3]).toMatchObject({ path: s.repos[3]!.path, dirty: false });
    expect(s.registry.list()).toEqual([]);
    // The Launchpad shows the same repositories as WIP items (no hosting accounts needed).
    const lp = ok(await s.services.launchpad.items(ws.id, { kinds: ['wip'] }));
    expect(lp.items.map((i) => at(s, i.repoPath))).toEqual([0, 1, 2]);
    expect(lp.counts).toEqual({ pr: 0, issue: 0, wip: 3 });
  });

  it('reports behind/ahead after a fetch and an in-progress operation as dirty', async () => {
    const s = await open(1);
    const [one] = s.repos as [Repo];
    await s.pushFromElsewhere(one, { 'x.txt': 'x\n' });
    await s.git(one, ['fetch', '-q']);
    await one.writeFile('one.txt', 'local\n');
    await s.git(one, ['commit', '-q', '-am', 'local']);
    const ws = await workspaceOf(s, 'ab', s.repos);
    const r = ok(await s.services.wip.repos(ws.id, { includeClean: true }));
    expect(r.repos[0]?.upstream).toEqual({ ahead: 1, behind: 1 });
  });
});

describe('synced workspaces on disk', () => {
  it('syncs a folder, follows additions and removals, relocates a moved repository', async () => {
    const s = await open(2);
    const root = join(s.scratch, 'code');
    await mkdir(root, { recursive: true });
    const [one, two] = s.repos as [Repo, Repo];
    await s.git(one, ['clone', '-q', one.remotes['origin']!, join(root, 'alpha')]);
    await s.git(one, ['clone', '-q', two.remotes['origin']!, join(root, 'beta')]);
    await mkdir(join(root, 'notes'), { recursive: true });
    const first = ok(await s.services.workspaces.syncFolder(root));
    expect(first.workspace.repos.map((r) => r.name)).toEqual(['alpha', 'beta']);

    await s.git(one, ['clone', '-q', one.remotes['origin']!, join(root, 'gamma')]);
    await rm(join(root, 'alpha'), { recursive: true, force: true });
    const second = ok(await s.services.workspaces.syncFolder(root));
    expect(second).toMatchObject({ added: 1, removed: 1 });
    expect(second.workspace.repos.map((r) => r.name)).toEqual(['beta', 'gamma']);

    // beta moves: it shows up as missing, then relocation repairs the workspace.
    const betaId = second.workspace.repos[0]?.id ?? '';
    const elsewhere = join(s.scratch, 'moved-beta');
    await rename(join(root, 'beta'), elsewhere);
    const missing = ok(await s.services.workspaces.missingRepos());
    expect(missing.map((m) => m.repo.id)).toEqual([betaId]);
    const fixed = ok(await s.services.workspaces.relocate(betaId, elsewhere));
    expect(fixed.path).toBe(elsewhere);
    const fetched = ok(await s.services.workspaces.bulk('fetch', second.workspace.id));
    expect(fetched.items.map((i) => i.status)).toEqual(['ok', 'ok']);
  });

  it('imports a .code-workspace file with relative folders and sub-folders', async () => {
    const s = await open(2);
    const [one, two] = s.repos as [Repo, Repo];
    await mkdir(join(one.path, 'pkg'), { recursive: true });
    const file = join(s.scratch, 'team.code-workspace');
    await writeFile(
      file,
      `// shared\r\n{\r\n  "folders": [\r\n    { "path": ${JSON.stringify(one.path)}, "name": "Uno" },\r\n    { "path": ${JSON.stringify(join(one.path, 'pkg'))} },\r\n    { "path": ${JSON.stringify(two.path)} },\r\n    { "path": "does-not-exist" },\r\n  ],\r\n}\r\n`,
    );
    expect(await readFile(file, 'utf8')).toContain('\r\n');
    const r = ok(await s.services.workspaces.importCodeWorkspace(file));
    expect(r.workspace.name).toBe('team');
    expect(r.workspace.repos.map((x) => x.name)).toEqual(['Uno', two.path.split('/').pop()]);
    expect(r.skipped.map((x) => x.reason).sort()).toEqual(['duplicate', 'missing']);
    const wip = ok(await s.services.wip.repos(r.workspace.id, { includeClean: true }));
    expect(wip.repos).toHaveLength(2);
  });

  it('adds only real repositories to a manual workspace', async () => {
    const s = await open(1);
    const ws = ok(await s.services.workspaces.create({ name: 'manual' }));
    const plain = join(s.scratch, 'plain');
    await mkdir(plain, { recursive: true });
    const bad = await s.services.workspaces.addRepo(ws.id, plain);
    expect(!bad.ok && bad.error.code).toBe('NotARepository');
    const good = ok(await s.services.workspaces.addRepo(ws.id, s.repos[0]!.path));
    expect(good.name).toBe(s.repos[0]!.path.split('/').pop());
  });
});
