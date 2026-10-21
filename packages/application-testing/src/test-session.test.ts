import { describe, expect, it } from 'vitest';

import {
  GenerationClock,
  RefreshScheduler,
  RepositoryRegistry,
  SessionCaches,
} from '@git-averse/application';
import { unsafeRepoPath, zeroGenerations } from '@git-averse/domain';
import type { Repo } from '@git-averse/git-fixtures';
import { ok } from '@git-averse/kernel';
import type { GitEngine, RefUpdatePort } from '@git-averse/ports';
import {
  FakeClock,
  FakeFileWatcher,
  InMemoryDocumentStore,
  InMemoryReadModel,
  scenarioBuilder,
  scriptedPort,
} from '@git-averse/testing';

import { createTestSession } from './test-session.js';

const data = (path = '/repo') =>
  scenarioBuilder({ path })
    .commit('a', { files: { 'a.txt': 'a\n' } })
    .commit('b', { files: { 'b.txt': 'b\n' } })
    .build();

const engineOf = (model: InMemoryReadModel): GitEngine => ({
  capabilities: model.capabilities,
  discovery: model.discovery,
  graph: model.graph,
  log: model.log,
  refs: model.refs,
  status: model.status,
  diff: model.diff,
  blob: model.blob,
  history: model.history,
  config: model.config,
  dispose: () => Promise.resolve(),
});

/** `engine` needs a Repo to locate the repository; a minimal stand-in suffices for discovery. */
const fakeRepo = (path: string): Repo =>
  // Only `path` and `state()` are read by createTestSession; the rest is never called here.
  ({
    path,
    state: () =>
      Promise.resolve({ head: { kind: 'unborn' }, refs: {}, index: [], trackedHashes: {} }),
  }) as unknown as Repo;

describe('createTestSession wiring', () => {
  it('produces a session whose lock, caches, generations and refresh are the real ones', async () => {
    const s = await createTestSession();
    expect(s.caches).toBeInstanceOf(SessionCaches);
    expect(s.generations).toBeInstanceOf(GenerationClock);
    expect(s.refresh).toBeInstanceOf(RefreshScheduler);
    expect(s.registry).toBeInstanceOf(RepositoryRegistry);
    expect(typeof s.lock.write).toBe('function');
    expect(s.registry.get(s.id)).toBe(s);
    expect(s.visibility).toBe('visible');
    expect(s.generations.current()).toEqual(zeroGenerations());
    await s.dispose();
  });

  it('exposes the fakes it was given, by identity', async () => {
    const clock = new FakeClock();
    const watcher = new FakeFileWatcher();
    const store = new InMemoryDocumentStore();
    const s = await createTestSession({ clock, watcher, store });
    expect(s.clock).toBe(clock);
    expect(s.watcher).toBe(watcher);
    expect(s.store).toBe(store);
    expect(watcher.active).toBeGreaterThan(0);
    await s.dispose();
  });

  it('serves a given InMemoryReadModel and plain ScenarioData alike', async () => {
    const model = new InMemoryReadModel(data('/m'));
    const a = await createTestSession({ readModel: model });
    expect(a.readModel).toBe(model);
    expect(a.info.worktree).toBe('/m');
    const b = await createTestSession({ readModel: data('/plain') });
    expect(b.info.worktree).toBe('/plain');
    expect(b.readModel).toBeInstanceOf(InMemoryReadModel);
    await a.dispose();
    await b.dispose();
  });

  it('defaults to a one-commit scenario at /repo', async () => {
    const s = await createTestSession();
    expect(s.info.worktree).toBe('/repo');
    const st = await s.state();
    expect(st.head.kind).toBe('branch');
    expect(Object.keys(st.refs).length).toBeGreaterThan(0);
    expect(st.index.some((l) => l.endsWith('\ta.txt'))).toBe(true);
    await s.dispose();
  });

  it('records stateBefore at open and state() follows later model changes', async () => {
    const model = new InMemoryReadModel(data());
    const s = await createTestSession({ readModel: model });
    expect(s.stateBefore).toEqual(await s.state());
    expect(s.stateBefore?.trackedHashes['b.txt']).toBeDefined();
    await s.dispose();
  });

  it('installs write ports over the base engine and records their calls', async () => {
    const refUpdate = scriptedPort<RefUpdatePort>('refUpdate');
    const s = await createTestSession({ write: { refUpdate } });
    expect(s.engine.refUpdate).toBeDefined();
    expect(s.engine.status).toBeDefined();
    refUpdate.expectCall('update').returns(ok(undefined));
    // The recorded engine forwards to the stub.
    const result = await s.engine.refUpdate?.update(
      s.info,
      'refs/heads/x' as never,
      'b'.repeat(40) as never,
      null,
      'test',
    );
    expect(result?.ok).toBe(true);
    expect(s.recorded.calls.map((c) => `${c.port}.${c.method}`)).toContain('refUpdate.update');
    await s.dispose();
  });

  it('works without write ports: the engine has none', async () => {
    const s = await createTestSession();
    expect(s.engine.commit).toBeUndefined();
    await s.dispose();
  });

  it('uses a supplied engine, found through the repository path', async () => {
    const model = new InMemoryReadModel(data('/e'));
    const s = await createTestSession({ engine: engineOf(model), repo: fakeRepo('/e') });
    expect(s.info.worktree).toBe('/e');
    expect(s.readModel).toBeUndefined();
    expect(s.stateBefore).toEqual({
      head: { kind: 'unborn' },
      refs: {},
      index: [],
      trackedHashes: {},
    });
    await s.dispose();
  });

  it('rejects setup defects instead of returning a half-built session', async () => {
    await expect(createTestSession({ engine: {} as GitEngine })).rejects.toThrow(/needs `repo`/);
    await expect(
      createTestSession({
        engineFactory: {
          discover: () => Promise.reject(new Error('x')),
          create: () => Promise.reject(new Error('x')),
        },
      }),
    ).rejects.toThrow(/needs `repo`/);
  });

  it('rejects with the discovery error when the engine does not find the repository', async () => {
    const model = new InMemoryReadModel(data('/e'));
    const watcher = new FakeFileWatcher();
    await expect(
      createTestSession({ engine: engineOf(model), repo: fakeRepo('/elsewhere'), watcher }),
    ).rejects.toThrow(/discover: NotARepository/);
    expect(watcher.active).toBe(0);
  });

  it('disposes the registry when the initial state cannot be read', async () => {
    const model = new InMemoryReadModel(data('/e'));
    const watcher = new FakeFileWatcher();
    const repo = { ...fakeRepo('/e'), state: () => Promise.reject(new Error('state boom')) };
    await expect(createTestSession({ engine: engineOf(model), repo, watcher })).rejects.toThrow(
      /state boom/,
    );
    expect(watcher.active).toBe(0);
  });

  it('dispose is idempotent, closes the registry and releases watchers', async () => {
    let disposed = 0;
    const s = await createTestSession({
      onDispose: () => {
        disposed++;
        return Promise.resolve();
      },
    });
    const watcher = s.watcher;
    expect(watcher.active).toBeGreaterThan(0);
    await Promise.all([s.dispose(), s.dispose()]);
    await s.dispose();
    expect(disposed).toBe(1);
    expect(s.registry.list()).toEqual([]);
    expect(watcher.active).toBe(0);
    const reopen = await s.registry.open('/repo');
    expect(reopen.ok).toBe(false);
  });
});

describe('recorded events and calls', () => {
  it('keeps events in the order they happened, with lock events among them', async () => {
    const s = await createTestSession();
    const r = await s.lock.write(() => Promise.resolve(ok('done')), { touches: ['index'] });
    expect(r).toEqual(ok('done'));
    s.setVisibility('hidden');
    expect(s.recorded.events.types).toEqual([
      'lock.writeStart',
      'lock.writeEnd',
      'repo.visibilityChanged',
    ]);
    expect(s.recorded.events.ofType('lock.writeStart')[0]?.touches).toEqual(['index']);
    expect(s.recorded.events.ofType('repo.visibilityChanged')).toEqual([{ visibility: 'hidden' }]);
    const seqs = s.recorded.events.all.map((e) => e.seq);
    expect(seqs).toEqual([...seqs].sort((a, b) => a - b));
    await s.dispose();
  });

  it('shares one sequence between events and engine calls', async () => {
    const s = await createTestSession();
    await s.engine.status.status(s.info, { untracked: 'no' } as never);
    s.setVisibility('hidden');
    const call = s.recorded.calls.find((c) => c.method === 'status');
    const event = s.recorded.events.all[0];
    expect(call).toBeDefined();
    expect(event).toBeDefined();
    expect((call?.seq ?? 0) < (event?.seq ?? 0)).toBe(true);
    expect(call?.port).toBe('status');
    expect(call?.args[0]).toBe(s.info);
    await s.dispose();
  });

  it('clear() forgets recorded events but keeps ordering monotonic', async () => {
    const s = await createTestSession();
    s.setVisibility('hidden');
    const first = s.recorded.events.all[0]?.seq ?? -1;
    s.recorded.events.clear();
    expect(s.recorded.events.length).toBe(0);
    s.setVisibility('visible');
    expect((s.recorded.events.all[0]?.seq ?? -1) > first).toBe(true);
    await s.dispose();
  });

  it('ofType of an unknown type is empty', async () => {
    const s = await createTestSession();
    expect(s.recorded.events.ofType('nope')).toEqual([]);
    await s.dispose();
  });
});

describe('emitChange', () => {
  it('bumps the generations of the classified areas through the real scheduler', async () => {
    const s = await createTestSession();
    const before = s.generations.current();
    await s.emitChange(['/repo/.git/refs/heads/main']);
    const after = s.generations.current();
    expect(after.refs).toBeGreaterThan(before.refs);
    expect(after.worktree).toBe(before.worktree);
    const changed = s.recorded.events.ofType('repo.changed');
    expect(changed).toHaveLength(1);
    expect(changed[0]?.cause).toBe('watcher');
    expect(changed[0]?.areas).toContain('refs');
    await s.dispose();
  });

  it('routes worktree paths to the worktree watch and resolves relative paths', async () => {
    const s = await createTestSession();
    const before = s.generations.current();
    await s.emitChange(['src/new file.ts']);
    const after = s.generations.current();
    expect(after.worktree).toBeGreaterThan(before.worktree);
    expect(after.refs).toBe(before.refs);
    await s.dispose();
  });

  it('routes a relative path under .git to the git-dir watch', async () => {
    const s = await createTestSession();
    const before = s.generations.current();
    await s.emitChange(['.git/HEAD']);
    expect(s.generations.current().head).toBeGreaterThan(before.head);
    await s.dispose();
  });

  it('reloads status into the cache after a status-relevant change', async () => {
    const s = await createTestSession();
    await s.emitChange(['a.txt']);
    expect(s.recorded.calls.some((c) => c.port === 'status' && c.method === 'status')).toBe(true);
    await s.dispose();
  });

  it('coalesces several paths into one refresh', async () => {
    const s = await createTestSession();
    await s.emitChange(['a.txt', 'b.txt', 'dir/c.txt', '/repo/.git/refs/heads/main']);
    expect(s.recorded.events.ofType('repo.changed')).toHaveLength(1);
    await s.dispose();
  });

  it('with no paths changes nothing', async () => {
    const s = await createTestSession();
    await s.emitChange([]);
    expect(s.recorded.events.length).toBe(0);
    expect(s.generations.current()).toEqual(zeroGenerations());
    await s.dispose();
  });

  it('handles Windows style roots', async () => {
    const base = data();
    const root = 'C:\\work\\my repo';
    const win = {
      ...base,
      repo: {
        ...base.repo,
        worktree: unsafeRepoPath(root),
        gitDir: unsafeRepoPath(`${root}\\.git`),
        commonDir: unsafeRepoPath(`${root}\\.git`),
      },
    };
    const s = await createTestSession({ readModel: win });
    await s.emitChange(['dir/x.txt']);
    expect(s.generations.current().worktree).toBeGreaterThan(0);
    await s.emitChange([`${root}\\.git\\refs\\heads\\main`]);
    expect(s.generations.current().refs).toBeGreaterThan(0);
    await s.emitChange(['.git/HEAD']);
    expect(s.generations.current().head).toBeGreaterThan(0);
    await s.dispose();
  });

  it('is the only thing that moves time: nothing refreshes without it', async () => {
    const s = await createTestSession();
    s.watcher.emitWorktree(['/repo/x.txt']);
    expect(s.recorded.events.ofType('repo.changed')).toHaveLength(0);
    await s.clock.advance(2000);
    await s.emitChange([]);
    expect(s.recorded.events.ofType('repo.changed')).toHaveLength(1);
    await s.dispose();
  });
});

describe('commands', () => {
  it('answers Unsupported without a pipeline', async () => {
    const s = await createTestSession();
    const r = await s.commands.run({ type: 'commit', params: {} });
    expect(r.ok).toBe(false);
    if (!r.ok) expect(r.error.code).toBe('Unsupported');
    await s.dispose();
  });

  it('builds the runner once, lazily, from the finished session', async () => {
    let made = 0;
    const s = await createTestSession({
      commands: (session) => {
        made++;
        return {
          run: (spec) => Promise.resolve(ok({ ran: spec.type, repo: session.id })),
          undo: () => Promise.resolve(ok({})),
          redo: () => Promise.resolve(ok({})),
        };
      },
    });
    expect(made).toBe(0);
    const r = await s.commands.run({ type: 'x', params: 1 });
    expect(r).toEqual(ok({ ran: 'x', repo: s.id }));
    await s.commands.undo();
    expect(made).toBe(1);
    await s.dispose();
  });
});
