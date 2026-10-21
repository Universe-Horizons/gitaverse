import { describe, expect, it, vi } from 'vitest';

import { unsafeRepoId, type RepositoryInfo } from '@git-averse/domain';
import { AppError, deferred, err, ok, type AsyncResult } from '@git-averse/kernel';
import type { GitEngine } from '@git-averse/ports';
import {
  FakeClock,
  FakeFileWatcher,
  FakeMetrics,
  InMemoryFileSystem,
  InMemoryReadModel,
  RecordingLogger,
  scenarioBuilder,
} from '@git-averse/testing';

import { engineOf, makeInfo, seedGitDir } from './__fixtures__/harness.js';
import {
  RepositoryRegistry,
  type EngineFactory,
  type RegistryEvents,
} from './repository-registry.js';
import type { RepoEventMap } from './repository-session.js';
import { ResourceGovernor } from './resource-governor.js';

const mainInfo = makeInfo();
const wtInfo = makeInfo({
  root: '/wt/a',
  gitDir: '/repo/.git/worktrees/a',
  commonDir: '/repo/.git',
});
const spacedInfo = makeInfo({
  root: '/wt/my tree',
  gitDir: '/repo/.git/worktrees/my tree',
  commonDir: '/repo/.git',
});
const otherInfo = makeInfo({ id: 'other', root: '/other' });
/** Separate repositories whose engine reports the same id (and the same git dir name). */
const twins = [1, 2, 3].map((n) => makeInfo({ id: 'twin', root: `/twin${String(n)}` }));

function setup(o: { minWaitMs?: number } = {}) {
  const clock = new FakeClock();
  const fs = new InMemoryFileSystem({ clock });
  seedGitDir(fs);
  seedGitDir(fs, '/repo/.git/worktrees/a');
  seedGitDir(fs, '/other/.git');
  const watcher = new FakeFileWatcher();
  const logger = new RecordingLogger();
  const metrics = new FakeMetrics();
  const governor = new ResourceGovernor(
    { totalBytes: 1_000_000, maxCatFileProcesses: 4, backgroundAfterMs: 60_000 },
    clock,
  );
  const infos = [mainInfo, wtInfo, spacedInfo, otherInfo, ...twins];
  const model = new InMemoryReadModel(scenarioBuilder({ path: '/repo' }).commit('a').build());
  const engines: ReturnType<typeof engineOf>[] = [];
  let createGate: Promise<undefined> | undefined;
  const failures: { discover?: AppError; create?: AppError } = {};
  const calls = { discover: 0, create: 0 };
  const factory: EngineFactory = {
    discover: async (path): AsyncResult<RepositoryInfo> => {
      calls.discover++;
      if (failures.discover !== undefined) return err(failures.discover);
      const info = infos.find(
        (i) => i.worktree !== null && (path === i.worktree || path.startsWith(`${i.worktree}/`)),
      );
      return info === undefined
        ? err(AppError.create({ code: 'NotARepository', message: { key: 'n', fallback: 'no' } }))
        : ok(info);
    },
    create: async (): AsyncResult<GitEngine> => {
      calls.create++;
      if (createGate !== undefined) await createGate;
      if (failures.create !== undefined) return err(failures.create);
      const e = engineOf(model);
      engines.push(e);
      return ok(e);
    },
  };
  const registry = new RepositoryRegistry({
    engineFactory: factory,
    watcher,
    fs,
    clock,
    logger,
    metrics,
    governor,
    refresh: {
      idleRefreshIndexMs: 0,
      ...(o.minWaitMs === undefined ? {} : { minWaitMs: o.minWaitMs }),
    },
  });
  const registryEvents: string[] = [];
  registry.events.on('repo.opened', (e: RegistryEvents['repo.opened']) => {
    registryEvents.push(`opened:${e.summary.id}`);
  });
  registry.events.on('repo.closed', (e) => {
    registryEvents.push(`closed:${e.id}`);
  });
  return {
    clock,
    fs,
    watcher,
    logger,
    metrics,
    governor,
    registry,
    engines,
    calls,
    failures,
    registryEvents,
    gateCreate: () => {
      const g = deferred<undefined>();
      createGate = g.promise;
      return () => {
        g.resolve(undefined);
        createGate = undefined;
      };
    },
    /** Holds the git-dir watch start until released; `started` settles when it was requested. */
    gateWatch: () => {
      const started = deferred<undefined>();
      const g = deferred<undefined>();
      const original = watcher.watchGitDir.bind(watcher);
      vi.spyOn(watcher, 'watchGitDir').mockImplementation(async (...args) => {
        started.resolve(undefined);
        await g.promise;
        return original(...args);
      });
      return {
        started: started.promise,
        release: () => {
          g.resolve(undefined);
        },
      };
    },
  };
}

async function open(t: ReturnType<typeof setup>, path: string) {
  const r = await t.registry.open(path);
  if (!r.ok) throw new Error(`open failed: ${r.error.code}`);
  return r.value;
}

describe('RepositoryRegistry', () => {
  it('opens a repository into a started, watched session', async () => {
    const t = setup();
    const s = await open(t, '/repo');
    expect(s.id).toBe('scenario-repo');
    expect(s.info).toBe(mainInfo);
    expect(s.visibility).toBe('visible');
    expect(t.registry.get(s.id)).toBe(s);
    expect(t.registry.list()).toEqual([
      {
        id: 'scenario-repo',
        path: '/repo',
        gitDir: '/repo/.git',
        commonDir: '/repo/.git',
        worktreeGroup: '/repo/.git',
        isBare: false,
        isLinkedWorktree: false,
        visibility: 'visible',
        watching: true,
      },
    ]);
    expect(t.registryEvents).toEqual(['opened:scenario-repo']);
    expect(t.metrics.counterValue('session.opened')).toBe(1);
    expect(t.watcher.watches.map((w) => w.kind)).toEqual(['gitDir', 'worktree']);
  });

  it('delivers watcher changes to the session as repo.changed', async () => {
    const t = setup({ minWaitMs: 20 });
    const s = await open(t, '/repo');
    const changed: RepoEventMap['repo.changed'][] = [];
    s.events.on('repo.changed', (e) => changed.push(e));
    t.watcher.emitGitDir(['/repo/.git/refs/heads/feature']);
    t.watcher.emitWorktree(['/repo/src/a.ts']);
    await t.clock.advance(20);
    await t.clock.advance(0);
    expect(changed.map((e) => [e.areas, e.cause])).toEqual([[['refs', 'worktree'], 'watcher']]);
  });

  it('returns the open session for the same worktree (any path inside it)', async () => {
    const t = setup();
    const a = await open(t, '/repo');
    const b = await open(t, '/repo/src/deep');
    expect(b).toBe(a);
    expect(t.calls.create).toBe(1);
    expect(t.registry.list()).toHaveLength(1);
  });

  it('concurrent opens share one creation', async () => {
    const t = setup();
    const release = t.gateCreate();
    const p = [t.registry.open('/repo'), t.registry.open('/repo'), t.registry.open('/repo/x')];
    await t.clock.advance(0);
    release();
    const results = await Promise.all(p);
    const ids = results.map((r) => (r.ok ? r.value : undefined));
    expect(new Set(ids).size).toBe(1);
    expect(t.calls.create).toBe(1);
  });

  it('worktrees of one repository get distinct sessions sharing one git-dir watch', async () => {
    const t = setup();
    const main = await open(t, '/repo');
    const wt = await open(t, '/wt/a');
    const spaced = await open(t, '/wt/my tree');
    expect(main.id).toBe('scenario-repo');
    expect(wt.id).toBe('scenario-repo~a');
    expect(spaced.id).toBe('scenario-repo~my_tree');
    expect(t.watcher.watches.filter((w) => w.kind === 'gitDir')).toHaveLength(1);
    expect(t.watcher.watches.filter((w) => w.kind === 'worktree')).toHaveLength(3);
    const summaries = t.registry.list();
    expect(new Set(summaries.map((s) => s.worktreeGroup))).toEqual(new Set(['/repo/.git']));
    expect(summaries.map((s) => s.isLinkedWorktree)).toEqual([false, true, true]);
    // Both sessions receive a shared ref change.
    const seen: string[] = [];
    main.events.on('repo.changed', () => seen.push('main'));
    wt.events.on('repo.changed', () => seen.push('wt'));
    t.watcher.emitGitDir(['/repo/.git/refs/tags/v1']);
    await t.clock.advance(150);
    await t.clock.advance(0);
    expect(seen.sort()).toEqual(['main', 'wt']);
  });

  it('a session id collision suffixes a counter when the worktree name repeats', async () => {
    const t = setup();
    await open(t, '/repo');
    await open(t, '/wt/a');
    // Close the main worktree, reopen: the plain id is free again.
    await t.registry.close(unsafeRepoId('scenario-repo'));
    const again = await open(t, '/repo');
    expect(again.id).toBe('scenario-repo');
  });

  it('repeated colliding ids get a counter', async () => {
    const t = setup();
    const ids = [];
    for (const n of [1, 2, 3]) ids.push((await open(t, `/twin${String(n)}`)).id);
    expect(ids).toEqual(['twin', 'twin~.git', 'twin~.git~2']);
  });

  it('different repositories are independent', async () => {
    const t = setup();
    await open(t, '/repo');
    const other = await open(t, '/other');
    expect(other.id).toBe('other');
    expect(t.watcher.watches.filter((w) => w.kind === 'gitDir')).toHaveLength(2);
  });

  it('passes discovery and engine errors through without registering anything', async () => {
    const t = setup();
    const notRepo = await t.registry.open('/nowhere');
    expect(notRepo.ok).toBe(false);
    if (!notRepo.ok) expect(notRepo.error.code).toBe('NotARepository');
    t.failures.create = AppError.create({
      code: 'GitNotFound',
      message: { key: 'g', fallback: 'g' },
    });
    const noGit = await t.registry.open('/repo');
    expect(noGit.ok).toBe(false);
    if (!noGit.ok) expect(noGit.error.code).toBe('GitNotFound');
    expect(t.registry.list()).toEqual([]);
    expect(t.watcher.watches).toEqual([]);
  });

  it('close disposes the session, its engine, watches and budget', async () => {
    const t = setup();
    const s = await open(t, '/repo');
    await t.registry.close(s.id);
    await t.registry.close(s.id);
    expect(t.registry.get(s.id)).toBeUndefined();
    expect(t.registry.list()).toEqual([]);
    expect(t.engines[0]?.disposed()).toBe(1);
    expect(t.watcher.active).toBe(0);
    expect(t.governor.stats.sessions).toEqual([]);
    expect(t.registryEvents).toEqual(['opened:scenario-repo', 'closed:scenario-repo']);
    expect(t.metrics.counterValue('session.closed')).toBe(1);
    // Disposed sessions ignore visibility changes and emit nothing.
    s.setVisibility('hidden');
    expect(s.visibility).toBe('visible');
  });

  it('closing an unknown id is a no-op; close ignores cancellation', async () => {
    const t = setup();
    await t.registry.close(unsafeRepoId('nope'));
    const s = await open(t, '/repo');
    await t.registry.close(s.id, { signal: AbortSignal.abort() });
    expect(t.registry.list()).toEqual([]);
  });

  it('disposing a session directly removes it from the registry', async () => {
    const t = setup();
    const s = await open(t, '/repo');
    await s.dispose();
    expect(t.registry.get(s.id)).toBeUndefined();
    const again = await open(t, '/repo');
    expect(again).not.toBe(s);
  });

  it('a watcher that cannot start leaves a usable, unwatched session', async () => {
    const t = setup();
    t.watcher.failNext('Io', 'gitDir');
    const s = await open(t, '/repo');
    expect(t.registry.list()[0]?.watching).toBe(false);
    expect(t.logger.messages('warn')).toContain(
      'repository watcher unavailable; refresh on demand only',
    );
    const seen: string[][] = [];
    s.events.on('repo.changed', (e) => seen.push([...e.areas]));
    await s.refresh.forceRefresh(['worktree'], 'manual');
    expect(seen).toEqual([['worktree']]);
  });

  it('opens with the requested visibility', async () => {
    const t = setup();
    const r = await t.registry.open('/repo', { visibility: 'hidden' });
    expect(r.ok && r.value.visibility).toBe('hidden');
    expect(t.governor.stats.sessions[0]?.weight).toBe(2);
  });

  describe('cancellation and disposal', () => {
    it('an aborted signal before open returns Cancelled', async () => {
      const t = setup();
      const r = await t.registry.open('/repo', { signal: AbortSignal.abort() });
      expect(r.ok).toBe(false);
      if (!r.ok) expect(r.error.code).toBe('Cancelled');
      expect(t.calls.discover).toBe(0);
    });

    it('aborting while the engine is created disposes it and registers nothing', async () => {
      const t = setup();
      const release = t.gateCreate();
      const controller = new AbortController();
      const p = t.registry.open('/repo', { signal: controller.signal });
      await t.clock.advance(0);
      controller.abort();
      release();
      const r = await p;
      expect(r.ok).toBe(false);
      if (!r.ok) expect(r.error.code).toBe('Cancelled');
      await t.clock.advance(0);
      expect(t.engines[0]?.disposed()).toBe(1);
      expect(t.registry.list()).toEqual([]);
      expect(t.watcher.active).toBe(0);
    });

    it('a cancelled caller does not cancel the open for the others', async () => {
      const t = setup();
      const release = t.gateCreate();
      const controller = new AbortController();
      const p1 = t.registry.open('/repo', { signal: controller.signal });
      const p2 = t.registry.open('/repo');
      await t.clock.advance(0);
      controller.abort();
      release();
      const [r1, r2] = await Promise.all([p1, p2]);
      expect(r1.ok).toBe(false);
      expect(r2.ok).toBe(true);
      expect(t.registry.list()).toHaveLength(1);
    });

    it('an open of another path into a creation cancelled by its own callers retries', async () => {
      const t = setup();
      const release = t.gateCreate();
      const controller = new AbortController();
      const p1 = t.registry.open('/repo', { signal: controller.signal });
      await t.clock.advance(0);
      const p2 = t.registry.open('/repo/sub');
      await t.clock.advance(0);
      controller.abort();
      release();
      const [r1, r2] = await Promise.all([p1, p2]);
      expect(r1.ok).toBe(false);
      expect(r2.ok).toBe(true);
      expect(t.calls.create).toBe(2);
    });

    it('dispose closes every session and refuses later opens', async () => {
      const t = setup();
      await open(t, '/repo');
      await open(t, '/wt/a');
      await t.registry.dispose();
      await t.registry.dispose();
      expect(t.registry.list()).toEqual([]);
      expect(t.engines.map((e) => e.disposed())).toEqual([1, 1]);
      const r = await t.registry.open('/repo');
      expect(r.ok).toBe(false);
      if (!r.ok) expect(r.error.code).toBe('PreconditionFailed');
    });

    it('dispose while the watcher is starting releases the watch and registers nothing', async () => {
      const t = setup();
      const gate = t.gateWatch();
      const p = t.registry.open('/repo');
      await gate.started;
      expect(t.registry.list()).toHaveLength(1);
      const d = t.registry.dispose();
      gate.release();
      const r = await p;
      await d;
      expect(r.ok).toBe(false);
      if (!r.ok) expect(r.error.code).toBe('PreconditionFailed');
      await t.clock.advance(0);
      expect(t.registry.list()).toEqual([]);
      expect(t.watcher.active).toBe(0);
      expect(t.engines[0]?.disposed()).toBe(1);
      expect(t.governor.stats.sessions).toEqual([]);
      expect(t.registryEvents).toEqual(['closed:scenario-repo']);
    });

    it('closing the session while it is being opened fails the open without a retry', async () => {
      const t = setup();
      const gate = t.gateWatch();
      const p = t.registry.open('/repo');
      await gate.started;
      await t.registry.close(unsafeRepoId('scenario-repo'));
      gate.release();
      const r = await p;
      expect(r.ok).toBe(false);
      if (!r.ok) expect(r.error.code).toBe('PreconditionFailed');
      await t.clock.advance(0);
      expect(t.calls.create).toBe(1);
      expect(t.registry.list()).toEqual([]);
      expect(t.watcher.active).toBe(0);
      expect(t.engines[0]?.disposed()).toBe(1);
      // The registry is still usable.
      expect((await t.registry.open('/repo')).ok).toBe(true);
    });

    it('dispose during an open disposes the new engine', async () => {
      const t = setup();
      const release = t.gateCreate();
      const p = t.registry.open('/repo');
      await t.clock.advance(0);
      const d = t.registry.dispose();
      release();
      const r = await p;
      await d;
      expect(r.ok).toBe(false);
      if (!r.ok) expect(r.error.code).toBe('PreconditionFailed');
      expect(t.engines[0]?.disposed()).toBe(1);
    });
  });

  it('a throwing registry listener is logged and the open still succeeds', async () => {
    const t = setup();
    t.registry.events.on('repo.opened', () => {
      throw new Error('listener defect');
    });
    expect((await t.registry.open('/repo')).ok).toBe(true);
    expect(t.logger.messages('error')).toContain('registry listener threw');
  });
});
