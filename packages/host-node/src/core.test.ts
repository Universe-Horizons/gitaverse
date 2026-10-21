import { afterEach, describe, expect, it, vi } from 'vitest';

import { defineMethod, schemas, type MethodGroup } from '@git-averse/api';
import { AppError, ok } from '@git-averse/kernel';

import { fakeHost, flushMicrotasks, must, mustErr } from './__fixtures__/helpers.js';
import { coreVersion, createCore, disposeSteps, type Core, type CoreDeps } from './core.js';

const opened: Core[] = [];
afterEach(async () => {
  for (const c of opened.splice(0)) await c.dispose();
});

async function start(
  host = fakeHost(),
): Promise<{ core: Core; host: ReturnType<typeof fakeHost> }> {
  const core = must(await createCore(host.options));
  opened.push(core);
  return { core, host };
}

function group(name: string, ...methods: string[]): MethodGroup {
  // Any method with no parameters will do: borrow the schema of `app.version`.
  const spec = defineMethod(schemas.methods['app.version'], () =>
    Promise.resolve(ok({ name, version: 'x', protocol: 0 })),
  );
  return { name, methods: Object.fromEntries(methods.map((m) => [m, spec])) };
}

describe('createCore wiring', () => {
  it('serves the read and app-state groups and answers app.version', async () => {
    const { core } = await start();
    expect(core.server.methodNames).toEqual(
      expect.arrayContaining([
        'app.version',
        'repos.open',
        'graph.open',
        'appstate.get',
        'appstate.set',
      ]),
    );
    const v = must(await core.client.call('app.version', {}));
    expect(v).toMatchObject({ name: 'git-averse', version: coreVersion });
  });

  it('serves the local group (commands, undo journal, signing) over one command pipeline', async () => {
    const { core } = await start();
    expect(core.server.methodNames).toEqual(
      expect.arrayContaining([
        'commands.run',
        'undo.undo',
        'undo.redo',
        'staging.stageHunks',
        'commit.create',
        'branch.checkout',
        'stash.pop',
        'history.reset',
        'signing.status',
      ]),
    );
    const c = core.deps.commands;
    expect(c.registry.get('commit')).toBeDefined();
    expect(c.registry.get('signing.configure')).toBeDefined();
    expect(Object.keys(c.services).sort()).toEqual(
      [
        'branch',
        'commit',
        'history',
        'hooks',
        'ignore',
        'init',
        'stash',
        'staging',
        'submodule',
        'tag',
        'worktree',
      ].sort(),
    );
    expect(must(await core.client.call('commands.list' as never, {} as never))).toBeDefined();
  });

  it('exposes the dependencies the later groups need', async () => {
    const { core, host } = await start();
    const d = core.deps;
    expect(d.installation.executable).toBe('/usr/bin/git');
    expect(d.installation.version.raw).toBe('2.43.0');
    expect(d.clock).toBe(host.clock);
    expect(d.store).toBe(host.store);
    expect(Object.keys(d.queries).sort()).toEqual(
      ['blob', 'details', 'diff', 'graph', 'history', 'refs', 'search', 'status'].sort(),
    );
    expect(d.registry.list()).toEqual([]);
    expect(d.scheduler.stats.running).toBe(0);
    expect(d.governor.stats.catFile.max).toBe(core.limits.maxCatFileProcesses);
    expect(typeof d.appState.recents.list).toBe('function');
  });

  it('git is probed once, with the preferred path when given', async () => {
    const host = fakeHost({}, {});
    host.fs.seed({ '/opt/mine/git': 'bin' });
    host.spawner
      .on({ executable: '/opt/mine/git', args: ['--version'], exact: true })
      .stdout('git version 2.50.0\n')
      .exit(0)
      .persist();
    const core = must(await createCore({ ...host.options, gitPath: '/opt/mine/git' }));
    opened.push(core);
    expect(core.deps.installation.executable).toBe('/opt/mine/git');
    expect(host.spawner.calls.map((c) => c.spec.executable)).toEqual(['/opt/mine/git']);
  });

  it('registers the extra groups after the built-in ones, in the given order, with the deps', async () => {
    const host = fakeHost();
    const seen: CoreDeps[] = [];
    const order: string[] = [];
    const core = must(
      await createCore({
        ...host.options,
        groups: [
          (deps) => {
            seen.push(deps);
            order.push('first');
            return group('first', 'zz.one', 'zz.two');
          },
          (deps) => {
            seen.push(deps);
            order.push('second');
            return group('second', 'aa.three');
          },
        ],
      }),
    );
    opened.push(core);
    expect(order).toEqual(['first', 'second']);
    expect(seen).toEqual([core.deps, core.deps]);
    // Groups are registered in order (the server lists method names sorted).
    expect(core.server.methodNames).toEqual(
      expect.arrayContaining(['zz.one', 'zz.two', 'aa.three', 'app.version', 'appstate.get']),
    );
    const r = await core.client.call('zz.one' as never, {} as never);
    expect(r).toEqual({ ok: true, value: { name: 'first', version: 'x', protocol: 0 } });
  });

  it('a group that clashes with a built-in method makes createCore fail cleanly', async () => {
    const host = fakeHost();
    const e = mustErr(
      await createCore({ ...host.options, groups: [() => group('dup', 'app.version')] }),
    );
    expect(e.code).toBe('Internal');
    expect(e.message.key).toBe('error.host.startup');
    // Nothing leaks: the sinks were flushed on the way out.
    expect(host.sink.flushes).toBe(1);
  });

  it('a group factory that throws makes createCore fail with Internal', async () => {
    const host = fakeHost();
    const e = mustErr(
      await createCore({
        ...host.options,
        groups: [
          () => {
            throw new Error('boom');
          },
        ],
      }),
    );
    expect(e.code).toBe('Internal');
    expect(JSON.stringify(e.details)).toContain('boom');
  });

  it('app.doctor reports the host checks through the API', async () => {
    const { core } = await start();
    const d = must(await core.client.call('app.doctor', {}));
    expect(d.version).toBe(coreVersion);
    expect(d.checks.map((c) => c.id)).toEqual([
      'git',
      'scheduler',
      'watcher',
      'platform',
      'appData',
    ]);
    expect(d.checks.find((c) => c.id === 'watcher')?.details).toEqual({ backend: 'fs' });
    expect(d.checks.find((c) => c.id === 'git')?.details).toMatchObject({ version: '2.43.0' });
  });

  it('app state is backed by the document store under the state directory', async () => {
    const { core, host } = await start();
    must(
      await core.client.call('appstate.set', {
        key: 'recents',
        op: 'touch',
        path: '/work/my repo',
      }),
    );
    expect(host.store.writes.length).toBeGreaterThan(0);
    const got = must(await core.client.call('appstate.get', { key: 'recents' }));
    expect(got).toMatchObject({ key: 'recents', value: [{ path: '/work/my repo' }] });
  });

  it('unusable stored documents do not stop the core (the other keys work)', async () => {
    const host = fakeHost();
    host.store.seedRaw('appstate/recents', '{ this is not json');
    const { core } = await start(host);
    expect(host.sink.find('core.appState.loadFailed')).toHaveLength(1);
    const tabs = must(await core.client.call('appstate.get', { key: 'tabs' }));
    expect(tabs).toMatchObject({ key: 'tabs', value: [] });
  });

  it('log records reach the sinks and the ring buffer; the level filters', async () => {
    const host = fakeHost({}, { logLevel: 'info' });
    const { core } = await start(host);
    expect(host.sink.records.every((r) => r.level !== 'debug')).toBe(true);
    core.deps.logger.info('hello', { n: 1 });
    core.deps.logger.debug('hidden');
    expect(host.sink.find('hello')[0]?.fields).toEqual({ n: 1 });
    expect(host.sink.find('hidden')).toEqual([]);
    expect(core.recentLogs.snapshot().map((r) => r.msg)).toContain('hello');
    expect(host.sink.find('hello')[0]?.time).toBe(host.clock.now());
  });

  it('log records are redacted before they reach the sinks', async () => {
    const host = fakeHost();
    const { core } = await start(host);
    core.deps.logger.warn('fetch https://me:s3cr3t@example.com/x', {
      url: 'https://me:s3cr3t@example.com/x',
    });
    expect(JSON.stringify(host.sink.records)).not.toContain('s3cr3t');
  });

  it('warn-level records are republished as log events to API clients', async () => {
    const { core } = await start();
    const got: unknown[] = [];
    core.client.on('log', (e) => got.push(e));
    core.deps.logger.warn('careful');
    core.deps.logger.info('quiet');
    await flushMicrotasks();
    expect(got).toHaveLength(1);
    expect(got[0]).toMatchObject({ level: 'warn', msg: 'careful' });
  });
});

describe('createCore failures', () => {
  it('no git: GitNotFound, nothing else started, sinks flushed', async () => {
    const bare = fakeHost({ vars: { PATH: '/nowhere' } });
    must(await bare.fs.remove('/usr/bin/git', { recursive: false }));
    const e = mustErr(await createCore(bare.options));
    expect(e.code).toBe('GitNotFound');
    expect(bare.sink.flushes).toBe(1);
    expect(bare.watcher.active).toBe(0);
  });

  it('a preferred git that is too old: GitVersionUnsupported', async () => {
    const old = fakeHost();
    old.spawner
      .on({ executable: '/old/git', args: ['--version'], exact: true })
      .stdout('git version 2.30.0\n')
      .exit(0)
      .persist();
    old.fs.seed({ '/old/git': 'bin' });
    const e = mustErr(await createCore({ ...old.options, gitPath: '/old/git' }));
    expect(e.code).toBe('GitVersionUnsupported');
  });

  it('an explicit gitPath that does not exist never falls back to PATH', async () => {
    const host = fakeHost();
    const e = mustErr(await createCore({ ...host.options, gitPath: '/missing/git' }));
    expect(e.code).toBe('GitNotFound');
    expect(host.spawner.calls).toEqual([]);
  });

  it.each([
    ['logLevel', { logLevel: 'loud' as never }],
    ['limits.maxConcurrentGit', { limits: { maxConcurrentGit: 0 } }],
    ['appDataDir', { appDataDir: '' }],
  ])('invalid option %s: InvalidArgument before anything runs', async (field, patch) => {
    const host = fakeHost();
    const e = mustErr(await createCore({ ...host.options, ...patch }));
    expect(e.code).toBe('InvalidArgument');
    expect(e.details['field']).toBe(field);
    expect(host.spawner.calls).toEqual([]);
  });

  it('never throws: even a hostile option object yields an Err or a core', async () => {
    const host = fakeHost();
    const hostile = {
      ...host.options,
      get groups(): never {
        throw new Error('getter exploded');
      },
    };
    const r = await createCore(hostile);
    expect(r.ok).toBe(false);
  });
});

describe('options and defaults', () => {
  it('limits: defaults from the CPU count, overrides merged', async () => {
    const host = fakeHost({ cpuCount: 4 }, { limits: { cacheBytes: 4096 } });
    const { core } = await start(host);
    expect(core.limits.maxConcurrentGit).toBe(3);
    expect(core.limits.cacheBytes).toBe(4096);
    expect(core.deps.governor.stats.catFile.max).toBe(4);
  });

  it('the app data directory comes from the environment per platform', async () => {
    for (const platform of ['linux', 'darwin'] as const) {
      const host = fakeHost({ platform });
      const { core } = await start(host);
      const doctor = must(await core.client.call('app.doctor', {}));
      expect(doctor.checks.find((c) => c.id === 'appData')?.details).toMatchObject({
        path: host.env.appDataDir,
      });
    }
  });

  it('an explicit appDataDir is used for the state', async () => {
    const host = fakeHost({}, { appDataDir: '/data/custom dir' });
    const { core } = await start(host);
    const doctor = must(await core.client.call('app.doctor', {}));
    expect(doctor.checks.find((c) => c.id === 'appData')?.details).toMatchObject({
      path: '/data/custom dir',
    });
  });

  it('GIT_TRACE* reaches git only with inheritGitTrace; GNUPGHOME always does', async () => {
    const vars = { PATH: '/usr/bin', GNUPGHOME: '/home/u/.gnupg', GIT_TRACE: '/tmp/t.log' };
    const plain = await start(fakeHost({ vars }));
    expect(plain.core.deps.installation.env).toEqual({
      PATH: '/usr/bin',
      GNUPGHOME: '/home/u/.gnupg',
    });
    const traced = await start(fakeHost({ vars }, { inheritGitTrace: true }));
    expect(traced.core.deps.installation.env['GIT_TRACE']).toBe('/tmp/t.log');
    expect(traced.core.deps.installation.envPolicy).toEqual({ inheritTrace: true });
    expect(traced.host.spawner.calls[0]?.spec.env['GIT_TRACE_REDACT']).toBe('1');
  });

  it('the log level defaults to GIT_AVERSE_LOG, else warn', async () => {
    const quiet = fakeHost({}, {}, null);
    const { core } = await start(quiet);
    core.deps.logger.info('not shown');
    core.deps.logger.warn('shown');
    expect(quiet.sink.records.map((r) => r.msg)).toEqual(['shown']);
    const loud = fakeHost({ vars: { PATH: '/usr/bin', GIT_AVERSE_LOG: 'debug' } }, {}, null);
    const second = await start(loud);
    second.core.deps.logger.debug('now shown');
    expect(loud.sink.find('now shown')).toHaveLength(1);
  });
});

describe('dispose', () => {
  it('runs the steps in order and flushes the sinks last', async () => {
    const host = fakeHost();
    const core = must(await createCore(host.options));
    await core.dispose();
    expect(host.sink.steps()).toEqual([...disposeSteps]);
    expect(disposeSteps).toEqual(['server', 'registry', 'pools', 'scheduler', 'services', 'sinks']);
    expect(host.sink.timeline.at(-1)).toBe('flush');
    expect(host.sink.flushes).toBe(1);
    // The step records of the sinks step itself precede the flush it announces.
    expect(host.sink.timeline.lastIndexOf('core.dispose.step')).toBeLessThan(
      host.sink.timeline.lastIndexOf('flush'),
    );
  });

  it('the server stops before the registry, the registry before the pools', async () => {
    const host = fakeHost();
    const core = must(await createCore(host.options));
    const calls: string[] = [];
    vi.spyOn(core.server, 'dispose').mockImplementation(() => {
      calls.push('server');
      return Promise.resolve();
    });
    vi.spyOn(core.deps.registry, 'dispose').mockImplementation(() => {
      calls.push('registry');
      return Promise.resolve();
    });
    vi.spyOn(core.deps.queries.graph, 'dispose').mockImplementation(() => {
      calls.push('services');
    });
    await core.dispose();
    expect(calls).toEqual(['server', 'registry', 'services']);
  });

  it('is idempotent: concurrent and repeated calls share one run', async () => {
    const host = fakeHost();
    const core = must(await createCore(host.options));
    const a = core.dispose();
    const b = core.dispose();
    expect(a).toBe(b);
    await Promise.all([a, b]);
    await core.dispose();
    expect(host.sink.steps()).toEqual([...disposeSteps]);
    expect(host.sink.flushes).toBe(1);
  });

  it('after dispose the client answers an error instead of hanging or throwing', async () => {
    const host = fakeHost();
    const core = must(await createCore(host.options));
    await core.dispose();
    const r = await core.client.call('app.version', {});
    expect(r.ok).toBe(false);
  });

  it('a failing step is logged and the later steps still run', async () => {
    const host = fakeHost();
    const core = must(await createCore(host.options));
    vi.spyOn(core.deps.registry, 'dispose').mockRejectedValue(new Error('registry broke'));
    await expect(core.dispose()).resolves.toBeUndefined();
    const failed = host.sink.find('core.dispose.stepFailed');
    expect(failed).toHaveLength(1);
    expect(failed[0]?.fields['step']).toBe('registry');
    expect(host.sink.steps()).toEqual([...disposeSteps]);
    expect(host.sink.flushes).toBe(1);
  });

  it('a sink whose flush fails does not make dispose reject', async () => {
    const host = fakeHost();
    host.sink.failFlush = true;
    const core = must(await createCore(host.options));
    await expect(core.dispose()).resolves.toBeUndefined();
    expect(host.sink.find('core.sink.flushFailed')).toHaveLength(1);
  });

  it('every sink is flushed, also when the first one fails', async () => {
    const host = fakeHost();
    const second = new (host.sink.constructor as new () => typeof host.sink)();
    host.sink.failFlush = true;
    const core = must(await createCore({ ...host.options, sinks: [host.sink, second] }));
    await core.dispose();
    expect(second.flushes).toBe(1);
  });

  it('a sink that throws while the shutdown logs does not stop it', async () => {
    const host = fakeHost();
    let armed = false;
    const hostile = {
      write(): void {
        if (armed) throw new Error('sink exploded');
      },
    };
    const core = must(await createCore({ ...host.options, sinks: [hostile, host.sink] }));
    armed = true;
    await expect(core.dispose()).resolves.toBeUndefined();
  });

  it('waits for the scheduler to drain, polling the clock', async () => {
    const host = fakeHost();
    const core = must(await createCore(host.options));
    const slot = await core.deps.scheduler.acquire({ priority: 'visible' });
    let done = false;
    const disposing = core.dispose().then(() => {
      done = true;
    });
    await flushMicrotasks(50);
    await host.clock.advance(50);
    await flushMicrotasks(50);
    expect(done).toBe(false);
    expect(host.sink.steps()).not.toContain('services');
    slot.release();
    await host.clock.advance(10);
    await disposing;
    expect(done).toBe(true);
    expect(host.sink.steps()).toEqual([...disposeSteps]);
    expect(host.sink.find('core.dispose.schedulerNotDrained')).toEqual([]);
  });

  it('gives up draining after the grace period and says so', async () => {
    const host = fakeHost({}, { limits: { shutdownGraceMs: 100 } });
    const core = must(await createCore(host.options));
    await core.deps.scheduler.acquire({ priority: 'visible' });
    const disposing = core.dispose();
    await flushMicrotasks(50);
    await host.clock.advance(100);
    await flushMicrotasks(50);
    await host.clock.advance(20);
    await disposing;
    const warn = host.sink.find('core.dispose.schedulerNotDrained');
    expect(warn).toHaveLength(1);
    expect(warn[0]?.fields).toMatchObject({ running: 1 });
    expect(host.sink.steps()).toEqual([...disposeSteps]);
  });

  it('with a zero grace period it does not wait at all', async () => {
    const host = fakeHost({}, { limits: { shutdownGraceMs: 0 } });
    const core = must(await createCore(host.options));
    await core.deps.scheduler.acquire({ priority: 'visible' });
    await core.dispose();
    expect(host.sink.find('core.dispose.schedulerNotDrained')).toHaveLength(1);
  });

  it('stops the app-state watcher and the graph service', async () => {
    const host = fakeHost();
    const core = must(await createCore(host.options));
    const appState = vi.spyOn(core.deps.appState, 'dispose');
    const graph = vi.spyOn(core.deps.queries.graph, 'dispose');
    await core.dispose();
    expect(appState).toHaveBeenCalledOnce();
    expect(graph).toHaveBeenCalledOnce();
  });

  it('an error value from a closed core carries no raw throw', async () => {
    const host = fakeHost();
    const core = must(await createCore(host.options));
    await core.dispose();
    const r = await core.client.call('repos.list', {});
    if (!r.ok) expect(AppError.is(r.error) || typeof r.error.code === 'string').toBe(true);
  });
});
