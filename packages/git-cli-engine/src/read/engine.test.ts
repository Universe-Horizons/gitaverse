import { describe, expect, it } from 'vitest';

import { unsafeRepoPath, unsafeRepoRelativePath, unsafeRevspec } from '@git-averse/domain';
import { GitExecutor, ProcessScheduler, StderrClassifier } from '@git-averse/git-cli-exec';
import { noopMetrics } from '@git-averse/kernel';
import {
  FakeClock,
  FakeMetrics,
  FakeProcessSpawner,
  InMemoryFileSystem,
  RecordingLogger,
} from '@git-averse/testing';

import { fakeInstallation, fakeRepo, unitEngine, unwrap } from './__fixtures__/helpers.js';
import { ScriptedPool } from './__fixtures__/scripted-pool.js';

import { createGitCliReadEngine } from './index.js';

function deps(pool: (repo: unknown) => ScriptedPool) {
  const clock = new FakeClock();
  const spawner = new FakeProcessSpawner();
  const logger = new RecordingLogger();
  const executor = new GitExecutor({
    spawner,
    scheduler: new ProcessScheduler({
      maxConcurrent: 2,
      reservedInteractive: 1,
      perRepoMax: 2,
      clock,
      metrics: noopMetrics,
    }),
    clock,
    logger,
    metrics: new FakeMetrics(),
    classifier: new StderrClassifier(),
  });
  return {
    installation: fakeInstallation(),
    executor,
    fs: new InMemoryFileSystem(),
    clock,
    logger,
    pool,
  };
}

describe('createGitCliReadEngine', () => {
  it('exposes every read port and the installation capabilities with overrides applied', async () => {
    const u = unitEngine({ capabilitiesOverride: { aheadBehindFormat: false, sparseCone: false } });
    const e = u.engine;
    for (const port of [
      e.discovery,
      e.graph,
      e.log,
      e.refs,
      e.status,
      e.diff,
      e.blob,
      e.history,
      e.config,
    ]) {
      expect(port).toBeDefined();
    }
    expect(e.capabilities).toMatchObject({
      aheadBehindFormat: false,
      sparseCone: false,
      executable: '/usr/bin/git',
    });
    expect(e.capabilities.version).toEqual({ major: 2, minor: 43, patch: 0, raw: '2.43.0' });
    expect(Object.isFrozen(e.capabilities)).toBe(true);
    expect(unitEngine().engine.capabilities.aheadBehindFormat).toBe(true);
    expect(unitEngine({ version: '2.39.2' }).engine.capabilities.aheadBehindFormat).toBe(false);
    await e.dispose();
  });

  it('creates one pool per repository id and disposes them all, idempotently', async () => {
    const created: ScriptedPool[] = [];
    const engine = createGitCliReadEngine(
      deps(() => {
        const p = new ScriptedPool().add(
          { oid: 'a'.repeat(40), type: 'blob', body: new Uint8Array([104]) },
          'HEAD:f',
        );
        created.push(p);
        return p;
      }),
    );
    const f = unsafeRepoRelativePath('f');
    unwrap(await engine.blob.read(fakeRepo({ id: 'one' }), unsafeRevspec('HEAD'), f, {}));
    unwrap(await engine.blob.read(fakeRepo({ id: 'one' }), unsafeRevspec('HEAD'), f, {}));
    unwrap(await engine.blob.read(fakeRepo({ id: 'two' }), unsafeRevspec('HEAD'), f, {}));
    expect(created).toHaveLength(2);
    await engine.dispose();
    await engine.dispose();
    expect(created.map((p) => p.disposed)).toEqual([1, 1]);
    // A call after dispose gets a fresh pool.
    unwrap(await engine.blob.read(fakeRepo({ id: 'one' }), unsafeRevspec('HEAD'), f, {}));
    expect(created).toHaveLength(3);
    await engine.dispose();
  });

  it('linked worktrees (same repository id, own git dir) get their own pool', async () => {
    const created: { repo: unknown; pool: ScriptedPool }[] = [];
    const engine = createGitCliReadEngine(
      deps((repo) => {
        const p = new ScriptedPool().add(
          { oid: 'a'.repeat(40), type: 'blob', body: new Uint8Array([104]) },
          'HEAD:f',
        );
        created.push({ repo, pool: p });
        return p;
      }),
    );
    const main = fakeRepo({ id: 'shared' });
    const linked = {
      ...main,
      worktree: unsafeRepoPath('/repo-wt'),
      gitDir: unsafeRepoPath('/repo/.git/worktrees/wt'),
    };
    const f = unsafeRepoRelativePath('f');
    unwrap(await engine.blob.read(main, unsafeRevspec('HEAD'), f, {}));
    unwrap(await engine.blob.read(linked, unsafeRevspec('HEAD'), f, {}));
    unwrap(await engine.blob.read(linked, unsafeRevspec('HEAD'), f, {}));
    expect(created.map((c) => c.repo)).toEqual([main, linked]);
    await engine.dispose();
    expect(created.map((c) => c.pool.disposed)).toEqual([1, 1]);
  });

  it('dispose never rejects: a failing pool is logged and the others still stop', async () => {
    const pools: ScriptedPool[] = [];
    const d = deps(() => {
      const p = new ScriptedPool().add({ oid: 'a'.repeat(40), type: 'blob' }, 'HEAD:f');
      if (pools.length === 0) p.dispose = () => Promise.reject(new Error('boom'));
      pools.push(p);
      return p;
    });
    const engine = createGitCliReadEngine(d);
    const f = unsafeRepoRelativePath('f');
    unwrap(await engine.blob.read(fakeRepo({ id: 'one' }), unsafeRevspec('HEAD'), f, {}));
    unwrap(await engine.blob.read(fakeRepo({ id: 'two' }), unsafeRevspec('HEAD'), f, {}));
    await expect(engine.dispose()).resolves.toBeUndefined();
    expect(pools[1]?.disposed).toBe(1);
    expect(d.logger.messages('warn')).toContain('readEngine.pool.disposeFailed');
  });
});
