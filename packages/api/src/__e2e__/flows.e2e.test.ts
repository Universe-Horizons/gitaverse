/**
 * End-to-end flows through every transport on real repositories (see support.ts).
 */
import { afterAll, afterEach, beforeAll, describe, expect, it } from 'vitest';

import {
  RepoFixture,
  makeIsolatedGitEnv,
  scenarios,
  withExternalGit,
  type IsolatedGitEnv,
  type Repo,
} from '@git-averse/git-fixtures';
import { eventually } from '@git-averse/testing';

import { graphRowsFromDto } from '../dto.js';
import { defaultApiLimits } from '../method-group.js';
import type { ApiEvents } from '../schemas/methods.js';

import { bootCore, must, transportKinds, type Core, type TransportKind } from './support.js';

let env: IsolatedGitEnv;
const cleanup: (() => Promise<void>)[] = [];

beforeAll(async () => {
  env = await makeIsolatedGitEnv();
});

afterEach(async () => {
  for (const fn of cleanup.splice(0).reverse()) await fn();
});

afterAll(async () => {
  await env.dispose();
});

async function repoOf(b: { build(): Promise<Repo> }): Promise<Repo> {
  const repo = await b.build();
  cleanup.push(() => repo.dispose());
  return repo;
}

async function boot(repo: Repo, kind: TransportKind): Promise<Core> {
  const core = await bootCore(repo, kind);
  cleanup.push(() => core.dispose());
  return core;
}

const kinds = Object.keys(transportKinds) as TransportKind[];

describe.each(kinds)('API flows over %s', (kind) => {
  it('repos.open → graph.open → graph.rows → write file → repo.changed → status.get', async () => {
    const repo = await repoOf(
      scenarios.basic(RepoFixture.in(env)).commit('u', {
        files: { 'dir with space/ñ ü.txt': 'unicode\r\nline\r\n' },
      }),
    );
    const core = await boot(repo, kind);
    const { client } = core;
    const opened = must(await client.call('repos.open', { path: repo.path }));
    expect(opened.info.worktree).toBe(repo.path);

    const handle = must(await client.call('graph.open', { repoId: opened.repoId, order: 'topo' }));
    expect(handle.complete).toBe(true);
    const rows = must(await client.call('graph.rows', { handle: handle.id, from: 0, to: 50 }));
    expect(rows.lanes).toBeInstanceOf(Uint32Array);
    const decoded = graphRowsFromDto(rows);
    const headOid = repo.oid('u');
    expect(decoded[0]?.oid).toBe(headOid);
    expect(decoded[0]?.labels.map((l) => l.name)).toContain('main');
    expect(decoded.some((r) => r.labels.some((l) => l.name === 'feature'))).toBe(true);

    const clean = must(await client.call('status.get', { repoId: opened.repoId }));
    expect(clean.entries).toEqual([]);

    const changed: ApiEvents['repo.changed'][] = [];
    client.on('repo.changed', (e) => changed.push(e));
    await repo.writeFile('dir with space/ñ ü.txt', 'changed\r\n');
    await repo.writeFile('brand new.txt', 'new\n');
    await core.sync();
    await core.s.emitChange(['dir with space/ñ ü.txt', 'brand new.txt']);
    await core.s.clock.advance(defaultApiLimits.changedCoalesceMs);
    await eventually(() => changed.length > 0);
    expect(changed[0]?.repoId).toBe(opened.repoId);
    expect(changed.flatMap((e) => e.areas)).toContain('worktree');

    const dirty = must(await client.call('status.get', { repoId: opened.repoId }));
    // git lists tracked changes before untracked files.
    expect(dirty.entries.map((e) => [e.path, e.index, e.worktree])).toEqual([
      ['dir with space/ñ ü.txt', '.', 'M'],
      ['brand new.txt', '?', '?'],
    ]);

    const blob = must(
      await client.call('blob.read', {
        repoId: opened.repoId,
        rev: 'HEAD',
        path: 'dir with space/ñ ü.txt',
      }),
    );
    expect(blob.bytes).toBeInstanceOf(Uint8Array);
    expect(blob.text).toMatchObject({ content: 'unicode\r\nline\r\n', eol: 'crlf' });
    const file = must(
      await client.call('diff.file', {
        repoId: opened.repoId,
        spec: { kind: 'worktree' },
        path: 'dir with space/ñ ü.txt',
      }),
    );
    expect(file.hunks.length).toBeGreaterThan(0);
    const history = must(
      await client.call('history.file', { repoId: opened.repoId, path: 'dir with space/ñ ü.txt' }),
    );
    expect(history.items.map((h) => h.commit.oid)).toEqual([headOid]);
  });

  it('graph.replaced after an external commit; the old handle keeps answering', async () => {
    const repo = await repoOf(scenarios.basic(RepoFixture.in(env)));
    const core = await boot(repo, kind);
    const { client } = core;
    const opened = must(await client.call('repos.open', { path: repo.path }));
    const handle = must(await client.call('graph.open', { repoId: opened.repoId }));
    must(await client.call('graph.rows', { handle: handle.id, from: 0, to: 10 }));
    const replaced: ApiEvents['graph.replaced'][] = [];
    client.on('graph.replaced', (e) => replaced.push(e));

    await withExternalGit(repo, async (git) => {
      await git(['commit', '--allow-empty', '-m', 'external commit']);
    });
    await core.sync();
    await core.s.emitChange(['.git/refs/heads/main', '.git/HEAD', '.git/logs/HEAD']);
    await core.graph.whenIdle();
    await eventually(() => replaced.length > 0);

    const event = replaced[0];
    expect(event).toMatchObject({ repoId: opened.repoId, old: handle.id });
    if (event === undefined) return;
    expect(event.new.total).toBe(handle.total + 1);
    expect(event.anchors.length).toBeGreaterThan(0);
    const top = graphRowsFromDto(
      must(await client.call('graph.rows', { handle: event.new.id, from: 0, to: 1 })),
    );
    expect(top[0]?.subject).toBe('external commit');
    const old = must(await client.call('graph.rows', { handle: handle.id, from: 0, to: 1 }));
    expect(old.count).toBe(1);
  });

  it('concurrent requests with one cancelled', async () => {
    const repo = await repoOf(scenarios.basic(RepoFixture.in(env)));
    const core = await boot(repo, kind);
    const { client } = core;
    const { repoId } = must(await client.call('repos.open', { path: repo.path }));
    const controller = new AbortController();
    const calls = [
      client.call('refs.list', { repoId }),
      client.call('status.get', { repoId }),
      client.call(
        'commits.search',
        { repoId, query: { refs: 'all' } },
        { signal: controller.signal },
      ),
      client.call('graph.open', { repoId }),
      client.call('diff.summary', { repoId, spec: { kind: 'commit', oid: repo.oid('c') } }),
      client.call('commit.details', { repoId, oid: repo.oid('b') }),
    ];
    controller.abort();
    const [refs, status, cancelled, graph, diff, details] = await Promise.all(calls);
    expect(cancelled).toMatchObject({ ok: false, error: { code: 'Cancelled' } });
    for (const r of [refs, status, graph, diff, details]) expect(r?.ok).toBe(true);
    // The connection is still healthy afterwards.
    expect(must(await client.call('repos.list', {})).repos).toHaveLength(1);
  });

  it('events are scoped to connections that opened the repository', async () => {
    const repo = await repoOf(scenarios.basic(RepoFixture.in(env)));
    const core = await boot(repo, kind);
    const bystander = core.connect();
    must(await core.client.call('repos.open', { path: repo.path }));
    const mine: unknown[] = [];
    const theirs: unknown[] = [];
    core.client.on('repo.changed', (e) => mine.push(e));
    bystander.on('repo.changed', (e) => theirs.push(e));
    await repo.writeFile('README.md', 'edited\n');
    await core.sync();
    await core.s.emitChange(['README.md']);
    await core.s.clock.advance(defaultApiLimits.changedCoalesceMs);
    await eventually(() => mine.length > 0);
    // Let the other connection's frames (if any) arrive before asserting none came.
    must(await bystander.call('repos.list', {}));
    expect(theirs).toEqual([]);
  });
});
