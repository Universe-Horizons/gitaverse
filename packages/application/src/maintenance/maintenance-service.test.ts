import { afterEach, describe, expect, it } from 'vitest';

import { AppError, err, ok } from '@git-averse/kernel';

import type { CommandExecutor, CommandSpec, RunOptions } from '../commands/index.js';
import type { RepositorySession } from '../session/index.js';

import {
  FakeExtras,
  FakeMaintenance,
  maintenanceContext,
  steppingClock,
} from './__fixtures__/unit.js';
import { createMaintenanceServices, MaintenanceService } from './maintenance-service.js';
import type { MaintenanceReport } from './types.js';

const report: MaintenanceReport = { status: 'ok', tasks: [], durationMs: 1 };

class FakeExecutor {
  readonly specs: { spec: CommandSpec; o: RunOptions | undefined }[] = [];
  answer: ReturnType<CommandExecutor['run']> = Promise.resolve(
    ok({ opId: 'op', value: report, warnings: [] }),
  );
  run(
    _s: RepositorySession,
    spec: CommandSpec,
    o?: RunOptions,
  ): ReturnType<CommandExecutor['run']> {
    this.specs.push({ spec, o });
    return this.answer;
  }
}

const disposers: (() => Promise<void>)[] = [];
afterEach(async () => {
  for (const d of disposers.splice(0)) await d();
});

const session = {} as RepositorySession;

describe('MaintenanceService.run', () => {
  it('submits a normalised maintenance.run command and unwraps the report', async () => {
    const ex = new FakeExecutor();
    const s = new MaintenanceService({ executor: ex });
    const r = await s.run(session, ['commit-graph', 'gc', 'gc'], {
      gc: { prune: 'now' },
      opId: 'mine',
      timeoutMs: 5,
    });
    expect(r).toEqual({ ok: true, value: report });
    expect(ex.specs[0]?.spec).toEqual({
      type: 'maintenance.run',
      params: { tasks: ['gc', 'commit-graph'], gc: { prune: 'now' } },
    });
    expect(ex.specs[0]?.o).toEqual({ opId: 'mine', timeoutMs: 5 });
  });

  it('does not forward task options as run options and omits absent ones', async () => {
    const ex = new FakeExecutor();
    await new MaintenanceService({ executor: ex }).run(session, ['gc']);
    expect(ex.specs[0]?.spec.params).toEqual({ tasks: ['gc'] });
    expect(ex.specs[0]?.o).toEqual({});
  });

  it('rejects bad selections before touching the executor', async () => {
    const ex = new FakeExecutor();
    const s = new MaintenanceService({ executor: ex });
    const empty = await s.run(session, []);
    expect(!empty.ok && empty.error.code).toBe('InvalidArgument');
    const unknown = await s.run(session, ['rm' as never]);
    expect(!unknown.ok && unknown.error.code).toBe('InvalidArgument');
    expect(ex.specs).toEqual([]);
  });

  it('passes executor errors through', async () => {
    const ex = new FakeExecutor();
    ex.answer = Promise.resolve(err(AppError.cancelled()));
    const r = await new MaintenanceService({ executor: ex }).run(session, ['gc']);
    expect(!r.ok && r.error.code).toBe('Cancelled');
  });

  it('has single-task shortcuts', async () => {
    const ex = new FakeExecutor();
    const s = new MaintenanceService({ executor: ex });
    await s.gc(session);
    await s.commitGraph(session, { commitGraph: { changedPaths: false } });
    await s.lfsPrune(session);
    expect(ex.specs.map((x) => x.spec.params)).toEqual([
      { tasks: ['gc'] },
      { tasks: ['commit-graph'], commitGraph: { changedPaths: false } },
      { tasks: ['lfs-prune'] },
    ]);
  });
});

describe('MaintenanceService.capabilities', () => {
  async function sessionOf(port: FakeMaintenance | undefined, shallow = false) {
    const c = await maintenanceContext(port, { shallow });
    disposers.push(c.dispose);
    return c.ctx.session;
  }

  it('lists engine tasks and the commit-graph state', async () => {
    const port = new FakeMaintenance();
    port.graph = { present: false, changedPaths: false };
    const r = await new MaintenanceService({ executor: new FakeExecutor() }).capabilities(
      await sessionOf(port),
    );
    expect(r).toEqual({
      ok: true,
      value: {
        supported: ['gc', 'commit-graph'],
        commitGraph: { present: false, changedPaths: false },
      },
    });
  });

  it('adds extras, drops the commit-graph for shallow clones, and handles a missing port', async () => {
    const svc = new MaintenanceService({ executor: new FakeExecutor(), extras: new FakeExtras() });
    const shallow = await svc.capabilities(await sessionOf(new FakeMaintenance(), true));
    expect(shallow).toEqual({
      ok: true,
      value: { supported: ['maintenance', 'gc', 'lfs-prune'], commitGraph: null },
    });
    const none = await svc.capabilities(await sessionOf(undefined));
    expect(none).toEqual({
      ok: true,
      value: { supported: ['maintenance', 'lfs-prune'], commitGraph: null },
    });
    const bare = await new MaintenanceService({ executor: new FakeExecutor() }).capabilities(
      await sessionOf(undefined),
    );
    expect(bare).toEqual({ ok: true, value: { supported: [], commitGraph: null } });
  });

  it('returns the port error', async () => {
    const port = new FakeMaintenance();
    port.failures.set('hasCommitGraph', AppError.cancelled());
    const r = await new MaintenanceService({ executor: new FakeExecutor() }).capabilities(
      await sessionOf(port),
    );
    expect(!r.ok && r.error.code).toBe('Cancelled');
  });
});

describe('createMaintenanceServices', () => {
  it('returns the service and exactly one handler', () => {
    const s = createMaintenanceServices({ executor: new FakeExecutor(), clock: steppingClock() });
    expect(s.maintenance).toBeInstanceOf(MaintenanceService);
    expect(s.handlers.map((h) => h.type)).toEqual(['maintenance.run']);
  });
});
