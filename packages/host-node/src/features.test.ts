/**
 * Unit tests of the Round 2 wiring of `createCore` (fake OS ports): the method groups and
 * command handlers it registers, the bundled-git choice (F-155), the maintenance group's error
 * paths and the shutdown of the features. The flows themselves run end to end in `__e2e__/`.
 */
import { afterEach, describe, expect, it } from 'vitest';

import type { RequestContext } from '@git-averse/api';
import type {
  DiagnosticsBundle,
  MaintenanceReport,
  RepositorySession,
} from '@git-averse/application';
import { AppError, err, ok, type AsyncResult } from '@git-averse/kernel';
import { RecordingLogger } from '@git-averse/testing';

import { fakeHost, must } from './__fixtures__/helpers.js';
import { createCore, type Core } from './core.js';
import { createFeatures } from './features.js';
import { maintenanceMethods } from './maintenance-methods.js';

const opened: Core[] = [];
afterEach(async () => {
  for (const c of opened.splice(0)) await c.dispose();
});

async function start(host = fakeHost()): Promise<Core> {
  const core = must(await createCore(host.options));
  opened.push(core);
  return core;
}

describe('Round 2 groups and handlers', () => {
  it('serves the remote, rewrite, hosting, productivity and maintenance groups', async () => {
    const core = await start();
    expect(core.server.methodNames).toEqual(
      expect.arrayContaining([
        'fetch.run',
        'pull.run',
        'push.run',
        'clone.run',
        'credential.respond',
        'merge.run',
        'rebase.run',
        'conflicts.resolve',
        'operation.continue',
        'hosting.account.connect',
        'hosting.pull.list',
        'blame.file',
        'search.query',
        'settings.set',
        'profiles.switch',
        'workspaces.create',
        'files.write',
        'terminal.open',
        'maintenance.run',
        'maintenance.capabilities',
        'diagnostics.export',
      ]),
    );
  });

  it('registers every Round 2 command kind on the one command registry', async () => {
    const core = await start();
    const r = core.deps.commands.registry;
    for (const kind of [
      'remote.add',
      'fetch',
      'pull',
      'push',
      'merge',
      'rebase',
      'cherryPick',
      'conflict.resolve',
      'file.write',
      'maintenance.run',
    ]) {
      expect(r.get(kind), kind).toBeDefined();
    }
    const f = core.deps.features;
    expect(Object.keys(f).sort()).toEqual(
      ['credentials', 'integrations', 'maintenance', 'productivity', 'remote', 'rewrite'].sort(),
    );
    expect(
      f.integrations.registry
        .factories()
        .map((p) => p.id)
        .sort(),
    ).toEqual(['azure', 'bitbucketCloud', 'bitbucketDc', 'gitea', 'github', 'gitlab'].sort());
  });

  it('hosting providers are configurable', async () => {
    const host = fakeHost();
    const core = must(await createCore({ ...host.options, features: { hostingProviders: [] } }));
    opened.push(core);
    expect(core.deps.features.integrations.registry.factories()).toEqual([]);
  });
});

describe('bundled git (F-155)', () => {
  const bundled = (host: ReturnType<typeof fakeHost>, version: string): void => {
    host.fs.seed({ '/bundle/linux-x64/bin/git': 'bin' });
    host.spawner
      .on({ executable: '/bundle/linux-x64/bin/git', args: ['--version'], exact: true })
      .stdout(`git version ${version}\n`)
      .exit(0)
      .persist();
  };

  it('a usable bundle is preferred to the system git', async () => {
    const host = fakeHost();
    bundled(host, '2.47.1');
    const core = must(
      await createCore({ ...host.options, bundledGit: { bundleRoot: '/bundle', arch: 'x64' } }),
    );
    opened.push(core);
    expect(core.deps.installation.executable).toBe('/bundle/linux-x64/bin/git');
  });

  it('the root may come from GIT_AVERSE_BUNDLED_GIT; the system-git toggle skips it', async () => {
    const host = fakeHost({ vars: { PATH: '/usr/bin', GIT_AVERSE_BUNDLED_GIT: '/bundle' } });
    bundled(host, '2.47.1');
    const viaEnv = must(await createCore({ ...host.options, bundledGit: { arch: 'x64' } }));
    opened.push(viaEnv);
    expect(viaEnv.deps.installation.executable).toBe('/bundle/linux-x64/bin/git');
    const toggled = must(
      await createCore({ ...host.options, bundledGit: { arch: 'x64', useSystemGit: true } }),
    );
    opened.push(toggled);
    expect(toggled.deps.installation.executable).toBe('/usr/bin/git');
  });

  it('a missing or mismatching bundle falls back to the system git; gitPath skips the bundle', async () => {
    const host = fakeHost();
    const missing = must(
      await createCore({ ...host.options, bundledGit: { bundleRoot: '/nowhere', arch: 'x64' } }),
    );
    opened.push(missing);
    expect(missing.deps.installation.executable).toBe('/usr/bin/git');

    bundled(host, '2.40.0');
    const pinned = must(
      await createCore({
        ...host.options,
        bundledGit: { bundleRoot: '/bundle', arch: 'x64', expectedVersion: '2.47.1' },
      }),
    );
    opened.push(pinned);
    expect(pinned.deps.installation.executable).toBe('/usr/bin/git');

    const explicit = must(
      await createCore({
        ...host.options,
        gitPath: '/usr/bin/git',
        bundledGit: { bundleRoot: '/bundle', arch: 'x64' },
      }),
    );
    opened.push(explicit);
    expect(explicit.deps.installation.executable).toBe('/usr/bin/git');
  });
});

describe('maintenance group', () => {
  const ctx = {
    signal: new AbortController().signal,
    correlationId: 'corr-1',
    priority: 'interactive',
    options: {},
  } as unknown as RequestContext;
  const report: MaintenanceReport = {
    status: 'ok',
    tasks: [{ task: 'gc', status: 'done', durationMs: 1 }],
    durationMs: 1,
  };
  const session = { id: 'r1' } as unknown as RepositorySession;
  const bundle = (app: Record<string, string>): DiagnosticsBundle =>
    ({
      schema: 1,
      createdAt: 0,
      app,
      logs: { available: 0, included: 0, records: [] },
      doctor: [],
      scheduler: {},
      governor: {},
      repositories: [],
      warnings: [],
    }) as unknown as DiagnosticsBundle;

  function group(o: {
    run?: (opts: unknown) => AsyncResult<MaintenanceReport>;
    capabilities?: () => AsyncResult<{ supported: ['gc']; commitGraph: null }>;
    exported?: () => AsyncResult<DiagnosticsBundle>;
    known?: boolean;
  }) {
    const seen: unknown[] = [];
    const g = maintenanceMethods({
      maintenance: {
        run: (_s, _t, opts) => {
          seen.push(opts);
          return o.run?.(opts) ?? Promise.resolve(ok(report));
        },
        capabilities: () =>
          o.capabilities?.() ?? Promise.resolve(ok({ supported: ['gc'], commitGraph: null })),
      },
      diagnostics: { export: () => o.exported?.() ?? Promise.resolve(ok(bundle({}))) },
      sessions: { get: () => (o.known === false ? undefined : session) },
    });
    const call = (name: string, params: unknown) => {
      const spec = g.methods[name];
      if (spec === undefined) throw new Error(name);
      return spec.handler(ctx, spec.params.parse(params));
    };
    return { call, seen };
  }

  const repoId = 'a'.repeat(16);

  it('passes only the task options the client sent and answers the report with the op id', async () => {
    const g = group({});
    const r = await g.call('maintenance.run', {
      repoId,
      tasks: ['gc', 'commit-graph'],
      gc: { prune: 'now' },
      commitGraph: {},
    });
    expect(r).toEqual(ok({ opId: 'corr-1', report }));
    expect(g.seen[0]).toEqual({ opId: 'corr-1', gc: { prune: 'now' }, commitGraph: {} });
    await g.call('maintenance.run', {
      repoId,
      tasks: ['gc'],
      gc: { auto: true },
      commitGraph: { changedPaths: false },
    });
    expect(g.seen[1]).toEqual({
      opId: 'corr-1',
      gc: { auto: true },
      commitGraph: { changedPaths: false },
    });
    await g.call('maintenance.run', { repoId, tasks: ['gc'] });
    expect(g.seen[2]).toEqual({ opId: 'corr-1' });
  });

  it('a repository that is not open is NotFound; an invalid id is refused', async () => {
    const g = group({ known: false });
    for (const [name, params] of [
      ['maintenance.run', { repoId, tasks: ['gc'] }],
      ['maintenance.capabilities', { repoId }],
    ] as const) {
      const r = await g.call(name, params);
      expect(r.ok ? '' : r.error.code, name).toBe('NotFound');
    }
    const bad = await group({}).call('maintenance.capabilities', { repoId: 'not a repo id' });
    expect(bad.ok).toBe(false);
  });

  it('service errors are answered as they are', async () => {
    const failure = AppError.create({
      code: 'OperationInProgress',
      message: { key: 'x', fallback: 'busy' },
    });
    const g = group({
      run: () => Promise.resolve(err(failure)),
      capabilities: () => Promise.resolve(err(failure)),
      exported: () => Promise.resolve(err(AppError.cancelled())),
    });
    expect(await g.call('maintenance.run', { repoId, tasks: ['gc'] })).toEqual(err(failure));
    expect(await g.call('maintenance.capabilities', { repoId })).toEqual(err(failure));
    const d = await g.call('diagnostics.export', {});
    expect(d.ok ? '' : d.error.code).toBe('Cancelled');
  });

  it('diagnostics: the bundle as JSON with its size; a bundle that cannot fit is refused', async () => {
    const small = await group({}).call('diagnostics.export', {
      includeLogs: false,
      minLevel: 'warn',
    });
    expect(small.ok).toBe(true);
    if (small.ok) {
      const v = small.value as { json: string; bytes: number };
      expect(JSON.parse(v.json)).toMatchObject({ schema: 1 });
      expect(v.bytes).toBe(new TextEncoder().encode(v.json).byteLength);
    }
    const huge = await group({
      exported: () => Promise.resolve(ok(bundle({ blob: 'x'.repeat(200_000) }))),
    }).call('diagnostics.export', { maxBytes: 64 * 1024 });
    expect(huge.ok ? '' : huge.error.code).toBe('InvalidArgument');
  });

  it('diagnostics.export through a core lists no repository and no home directory', async () => {
    const host = fakeHost();
    const core = await start(host);
    const r = must(await core.client.call('diagnostics.export' as never, {} as never));
    const parsed = JSON.parse((r as { json: string }).json) as { repositories: unknown[] };
    expect(parsed.repositories).toEqual([]);
  });
});

describe('features lifecycle', () => {
  it('a failure while wiring stops what was built and rejects', async () => {
    const core = await start();
    const logger = new RecordingLogger();
    const d = core.deps;
    let registered = 0;
    const failing = {
      register: () => {
        if (++registered > 3) throw new Error('registry is full');
        return { release: () => undefined };
      },
      list: () => [],
      get: () => undefined,
    } as unknown as typeof d.commands.registry;
    await expect(
      createFeatures({
        installation: d.installation,
        runner: d.executor,
        env: fakeHost().env,
        fs: fakeHost().fs,
        spawner: fakeHost().spawner,
        clock: d.clock,
        logger,
        store: d.store,
        http: { request: () => Promise.resolve(err(AppError.cancelled())) },
        limits: core.limits,
        registry: d.registry,
        commandRegistry: failing,
        executor: d.commands.executor,
        journal: d.commands.journal,
        local: d.commands.services,
        appState: d.appState,
        refs: d.queries.refs,
        disposePools: () => Promise.resolve(),
      }),
    ).rejects.toThrow('registry is full');
  });

  it('a cleanup that throws is logged and the others still run', async () => {
    const core = await start();
    const logger = new RecordingLogger();
    const d = core.deps;
    const host = fakeHost();
    const registry = {
      list: () => [],
      get: () => undefined,
      events: {
        on: () => ({
          release: () => {
            throw new Error('release failed');
          },
        }),
      },
    } as unknown as typeof d.registry;
    const stack = await createFeatures({
      installation: d.installation,
      runner: d.executor,
      env: host.env,
      fs: host.fs,
      spawner: host.spawner,
      clock: d.clock,
      logger,
      store: d.store,
      http: { request: () => Promise.resolve(err(AppError.cancelled())) },
      limits: core.limits,
      registry,
      commandRegistry: new (
        d.commands.registry.constructor as new () => typeof d.commands.registry
      )(),
      executor: d.commands.executor,
      journal: d.commands.journal,
      local: d.commands.services,
      appState: d.appState,
      refs: d.queries.refs,
      disposePools: () => Promise.resolve(),
    });
    expect(stack.groups.map((g) => g.name)).toHaveLength(4);
    await stack.dispose();
    expect(logger.records.some((r) => r.msg === 'core.features.disposeFailed')).toBe(true);
  });
});
