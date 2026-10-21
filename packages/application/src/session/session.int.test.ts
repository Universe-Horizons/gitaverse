/**
 * Real repositories (git-fixtures) + a real file watcher + the in-memory read model: watcher
 * events become `repo.changed` with the right areas; worktrees share one git-dir watch; chaos
 * from an external git process; commit-graph maintenance on real git.
 */
import { existsSync } from 'node:fs';
import { join } from 'node:path';

import { afterAll, beforeAll, describe, expect, it } from 'vitest';

import {
  parseRepoId,
  unsafeRepoPath,
  type ChangeArea,
  type RepositoryInfo,
} from '@git-averse/domain';
import {
  makeIsolatedGitEnv,
  RepoFixture,
  withExternalGit,
  type IsolatedGitEnv,
  type Repo,
} from '@git-averse/git-fixtures';
import { AppError, createLogger, err, noopMetrics, ok, type AsyncResult } from '@git-averse/kernel';
import type { GitEngine, MaintenancePort, RepositoryDiscoveryPort } from '@git-averse/ports';
import {
  defaultCapabilities,
  eventually,
  InMemoryReadModel,
  RecordingLogger,
  scenarioFromSnapshot,
} from '@git-averse/testing';

import { engineOf } from './__fixtures__/harness.js';
import { nodeFs, realClock, TestFileWatcher } from './__fixtures__/node-adapters.js';
import { CommitGraphMaintenance } from './commit-graph-maintenance.js';
import { createCompositeEngine } from './composite-engine.js';
import type { RefreshChange } from './refresh-scheduler.js';
import { RepositoryRegistry, type EngineFactory } from './repository-registry.js';
import type { RepoEventMap, RepositorySession } from './repository-session.js';
import { ResourceGovernor } from './resource-governor.js';

let env: IsolatedGitEnv;

beforeAll(async () => {
  env = await makeIsolatedGitEnv();
});

afterAll(async () => {
  await env.dispose();
});

const lines = (bytes: Uint8Array) =>
  new TextDecoder()
    .decode(bytes)
    .split('\n')
    .filter((l) => l !== '');

/** Discovery through real git (`rev-parse`), as the CLI engine does it. */
function gitDiscovery(repo: Repo, id: string): RepositoryDiscoveryPort {
  const unsupported = () =>
    err(AppError.create({ code: 'Unsupported', message: { key: 't', fallback: 'not in tests' } }));
  return {
    discover: async (path): AsyncResult<RepositoryInfo> => {
      const r = await repo.git(
        [
          'rev-parse',
          '--path-format=absolute',
          '--git-dir',
          '--git-common-dir',
          '--show-toplevel',
          '--is-shallow-repository',
        ],
        { cwd: path, expectFail: true },
      );
      if (r.code !== 0) {
        return err(
          AppError.create({
            code: 'NotARepository',
            message: { key: 'n', fallback: 'not a repo' },
          }),
        );
      }
      const [gitDir = '', commonDir = '', top = '', shallow = 'false'] = lines(r.stdout);
      const repoId = parseRepoId(id);
      if (!repoId.ok) return repoId;
      return ok({
        id: repoId.value,
        worktree: unsafeRepoPath(top),
        gitDir: unsafeRepoPath(gitDir),
        commonDir: unsafeRepoPath(commonDir),
        isBare: false,
        isShallow: shallow === 'true',
        objectFormat: 'sha1',
      });
    },
    head: async () => unsupported(),
    operationState: async () => unsupported(),
    init: async () => unsupported(),
  };
}

/** Engine: real-git discovery composed in front of the in-memory read model of the fixture. */
async function factoryFor(repo: Repo): Promise<EngineFactory> {
  const id = 'fixture-repo';
  const model = new InMemoryReadModel(scenarioFromSnapshot(await repo.snapshot(), repo, { id }));
  const discovery = gitDiscovery(repo, id);
  return {
    discover: (path, o) => discovery.discover(path, o),
    create: async (): AsyncResult<GitEngine> =>
      ok(createCompositeEngine([{ discovery }, engineOf(model)], defaultCapabilities)),
  };
}

async function makeRegistry(repo: Repo, watcher = new TestFileWatcher()) {
  const logger = new RecordingLogger({ level: 'warn' });
  const registry = new RepositoryRegistry({
    engineFactory: await factoryFor(repo),
    watcher,
    fs: nodeFs,
    clock: realClock,
    logger,
    metrics: noopMetrics,
    governor: new ResourceGovernor(
      { totalBytes: 16 * 1024 * 1024, maxCatFileProcesses: 4, backgroundAfterMs: 60_000 },
      realClock,
    ),
    refresh: { minWaitMs: 50, maxWaitMs: 500, idleRefreshIndexMs: 0 },
  });
  return { registry, watcher, logger };
}

/** Records `repo.changed` events and the raw notifications of a session. */
function record(session: RepositorySession) {
  const events: RepoEventMap['repo.changed'][] = [];
  const notified: RefreshChange[] = [];
  session.events.on('repo.changed', (e) => events.push(e));
  const original = session.refresh.notify.bind(session.refresh);
  session.refresh.notify = (changes) => {
    notified.push(...changes);
    original(changes);
  };
  return {
    events,
    notified,
    areas: (): Set<ChangeArea> => new Set(events.flatMap((e) => e.areas)),
    reset: () => {
      events.length = 0;
      notified.length = 0;
    },
  };
}

async function openOk(registry: RepositoryRegistry, path: string): Promise<RepositorySession> {
  const r = await registry.open(path);
  if (!r.ok) throw new Error(`open failed: ${r.error.code} ${r.error.message.fallback}`);
  return r.value;
}

const waitFor = (pred: () => boolean, message: string) =>
  eventually(pred, { timeoutMs: 10_000, intervalMs: 20, message });

describe('session over a real repository', () => {
  it('a file edit produces repo.changed with worktree', async () => {
    const repo = await RepoFixture.in(env)
      .commit('a', { files: { 'README.md': 'hello\n' } })
      .build();
    const { registry } = await makeRegistry(repo);
    try {
      const session = await openOk(registry, repo.path);
      const rec = record(session);
      await repo.writeFile('README.md', 'hello world\n');
      await repo.writeFile('dir with spaces/ünïcödé.txt', 'x\n');
      await waitFor(() => rec.areas().has('worktree'), 'worktree change');
      expect([...rec.areas()]).toEqual(['worktree']);
      expect(rec.events.every((e) => e.cause === 'watcher')).toBe(true);
    } finally {
      await registry.dispose();
      await repo.dispose();
    }
  });

  it('a commit by an external git produces head, refs and index', async () => {
    const repo = await RepoFixture.in(env)
      .commit('a', { files: { 'a.txt': 'a\n' } })
      .build();
    const { registry } = await makeRegistry(repo);
    try {
      const session = await openOk(registry, repo.path);
      const rec = record(session);
      await repo.writeFile('a.txt', 'b\n');
      await repo.git(['add', 'a.txt']);
      await waitFor(() => rec.areas().has('index'), 'staged change');
      // Let the staging settle before the commit, then look at the commit alone.
      await waitFor(() => session.refresh.stats.pending.length === 0, 'quiet');
      rec.reset();
      await withExternalGit(repo, (git) => git(['commit', '-q', '-m', 'external']));
      await waitFor(
        () => ['head', 'refs', 'index'].every((a) => rec.areas().has(a as ChangeArea)),
        'commit areas',
      );
      expect([...rec.areas()].sort()).toEqual(['head', 'index', 'refs']);
      expect(rec.notified.some((c) => c.ref === 'refs/heads/main')).toBe(true);
    } finally {
      await registry.dispose();
      await repo.dispose();
    }
  });

  it('creating a branch produces refs with the ref name', async () => {
    const repo = await RepoFixture.in(env)
      .commit('a', { files: { 'a.txt': 'a\n' } })
      .build();
    const { registry } = await makeRegistry(repo);
    try {
      const session = await openOk(registry, repo.path);
      const rec = record(session);
      await repo.git(['branch', 'new-thing']);
      await waitFor(() => rec.areas().has('refs'), 'refs change');
      expect([...rec.areas()]).toEqual(['refs']);
      expect(rec.notified).toContainEqual(
        expect.objectContaining({ area: 'refs', ref: 'refs/heads/new-thing' }),
      );
      // A nested name creates a directory first; the change is still seen as refs.
      rec.reset();
      await repo.git(['branch', 'feature/nested-ünï']);
      await waitFor(() => rec.areas().has('refs'), 'nested refs change');
      expect([...rec.areas()]).toEqual(['refs']);
    } finally {
      await registry.dispose();
      await repo.dispose();
    }
  });

  it('a stash produces stash and refs', async () => {
    const repo = await RepoFixture.in(env)
      .commit('a', { files: { 'a.txt': 'a\n' } })
      .build();
    const { registry } = await makeRegistry(repo);
    try {
      const session = await openOk(registry, repo.path);
      const rec = record(session);
      await repo.writeFile('a.txt', 'dirty\n');
      await waitFor(() => rec.areas().has('worktree'), 'dirty');
      await waitFor(() => session.refresh.stats.pending.length === 0, 'quiet');
      rec.reset();
      await withExternalGit(repo, (git) => git(['stash', 'push', '-q', '-m', 'wip']));
      await waitFor(() => rec.areas().has('stash') && rec.areas().has('refs'), 'stash areas');
      expect(rec.notified).toContainEqual(
        expect.objectContaining({ area: 'stash', ref: 'refs/stash' }),
      );
    } finally {
      await registry.dispose();
      await repo.dispose();
    }
  });

  it('two worktrees share one git-dir watch and both sessions receive events', async () => {
    const repo = await RepoFixture.in(env)
      .commit('a', { files: { 'a.txt': 'a\n' } })
      .worktree('wt-1', { branch: 'side' })
      .build();
    const { registry, watcher } = await makeRegistry(repo);
    try {
      const snapshot = await repo.snapshot();
      const linked = snapshot.worktrees.find((w) => w.branch === 'refs/heads/side');
      expect(linked).toBeDefined();
      const main = await openOk(registry, repo.path);
      const wt = await openOk(registry, linked?.path ?? '');
      expect(wt.id).not.toBe(main.id);
      expect(watcher.gitDirWatches).toBe(1);
      expect(registry.list().map((s) => s.worktreeGroup)).toEqual([
        main.info.commonDir,
        main.info.commonDir,
      ]);
      const recMain = record(main);
      const recWt = record(wt);
      await repo.git(['tag', 'v1']);
      await waitFor(() => recMain.areas().has('refs') && recWt.areas().has('refs'), 'shared tag');
      // A commit in the linked worktree moves its HEAD's branch: head for it, refs for both.
      await withExternalGit(repo, (git) =>
        git(['-C', linked?.path ?? '', 'commit', '-q', '--allow-empty', '-m', 'in worktree']),
      );
      await waitFor(() => recWt.areas().has('head'), 'linked worktree head');
      // Closing one keeps the shared watch for the other.
      await registry.close(main.id);
      recWt.reset();
      await repo.git(['branch', 'after-close']);
      await waitFor(() => recWt.areas().has('refs'), 'still watched');
    } finally {
      await registry.dispose();
      await repo.dispose();
    }
  });

  it('chaos: external commits, checkouts and gc while the session refreshes', async () => {
    const repo = await RepoFixture.in(env)
      .commit('a', { files: { 'a.txt': 'a\n' } })
      .branch('other')
      .build();
    const { registry, logger } = await makeRegistry(repo);
    try {
      const session = await openOk(registry, repo.path);
      const rec = record(session);
      const failures: RepoEventMap['refresh.failed'][] = [];
      session.events.on('refresh.failed', (e) => failures.push(e));
      const done = { stop: false };
      const reader = (async () => {
        let reads = 0;
        while (!done.stop) {
          await session.refresh.forceRefresh(['refs', 'index'], 'manual');
          const r = await session.caches.load('status', () =>
            session.lock.worktreeRead((signal) =>
              session.engine.status.status(session.info, { untracked: 'all' }, { signal }),
            ),
          );
          expect(r.ok).toBe(true);
          reads++;
          await new Promise((resolve) => setTimeout(resolve, 5));
        }
        return reads;
      })();
      await withExternalGit(repo, async (git) => {
        for (let i = 0; i < 6; i++) {
          await repo.writeFile('a.txt', `v${String(i)}\n`);
          await git(['commit', '-q', '-am', `c${String(i)}`]);
          await git(['checkout', '-q', i % 2 === 0 ? 'other' : 'main']);
          if (i === 3) await git(['gc', '-q', '--prune=now']);
        }
      });
      done.stop = true;
      expect(await reader).toBeGreaterThan(0);
      await waitFor(
        () => session.refresh.stats.pending.length === 0 && !session.refresh.stats.writing,
        'quiescence',
      );
      // Generations only ever grow, and the last event reports the current ones.
      for (let i = 1; i < rec.events.length; i++) {
        const prev = rec.events[i - 1]?.generations;
        const next = rec.events[i]?.generations;
        if (prev === undefined || next === undefined) continue;
        for (const a of Object.keys(next) as ChangeArea[])
          expect(next[a]).toBeGreaterThanOrEqual(prev[a]);
      }
      await waitFor(
        () =>
          JSON.stringify(rec.events.at(-1)?.generations) ===
          JSON.stringify(session.generations.current()),
        'last event is current',
      );
      expect(failures).toEqual([]);
      expect(logger.messages('error')).toEqual([]);
      expect(session.lock.state).toEqual({ readers: 0, writer: false, queued: 0 });
    } finally {
      await registry.dispose();
      await repo.dispose();
    }
  });
});

describe('CommitGraphMaintenance on real git', () => {
  it('writes a commit-graph through the MaintenancePort and then reports it present', async () => {
    const repo = await RepoFixture.in(env)
      .commit('a', { files: { 'a.txt': 'a\n' } })
      .commit('b', { files: { 'b.txt': 'b\n' } })
      .build();
    const maintenance: MaintenancePort = {
      hasCommitGraph: async () => {
        const present =
          existsSync(join(repo.gitDir, 'objects', 'info', 'commit-graph')) ||
          existsSync(join(repo.gitDir, 'objects', 'info', 'commit-graphs'));
        return ok({ present, changedPaths: present });
      },
      writeCommitGraph: async (_repo, opts) => {
        const r = await repo.git(
          [
            'commit-graph',
            'write',
            '--reachable',
            ...(opts.changedPaths ? ['--changed-paths'] : []),
          ],
          { expectFail: true },
        );
        return r.code === 0
          ? ok(undefined)
          : err(AppError.create({ code: 'GitFailed', message: { key: 'g', fallback: r.stderr } }));
      },
      gc: async () => ok(undefined),
    };
    const base = await factoryFor(repo);
    const factory: EngineFactory = {
      discover: base.discover,
      create: async (info, o) => {
        const engine = await base.create(info, o);
        return engine.ok
          ? ok(createCompositeEngine([{ maintenance }, engine.value], defaultCapabilities))
          : engine;
      },
    };
    const registry = new RepositoryRegistry({
      engineFactory: factory,
      watcher: new TestFileWatcher(),
      fs: nodeFs,
      clock: realClock,
      logger: createLogger([], 'silent'),
      metrics: noopMetrics,
      governor: new ResourceGovernor(
        { totalBytes: 1 << 20, maxCatFileProcesses: 1, backgroundAfterMs: 1000 },
        realClock,
      ),
      refresh: { idleRefreshIndexMs: 0 },
    });
    try {
      const session = await openOk(registry, repo.path);
      const changed: ChangeArea[][] = [];
      session.events.on('repo.changed', (e) => changed.push([...e.areas]));
      const m = new CommitGraphMaintenance();
      expect(await m.ensure(session)).toEqual(ok('scheduled'));
      await m.whenIdle();
      expect(existsSync(join(repo.gitDir, 'objects', 'info', 'commit-graph'))).toBe(true);
      expect(await m.ensure(session)).toEqual(ok('present'));
      await waitFor(() => changed.some((a) => a.includes('objects')), 'objects refreshed');
    } finally {
      await registry.dispose();
      await repo.dispose();
    }
  });
});
