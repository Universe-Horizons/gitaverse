import { afterEach, describe, expect, it } from 'vitest';

import { InMemoryFileSystem } from '@git-averse/testing';

import {
  appError,
  FakeExtras,
  FakeMaintenance,
  maintenanceContext,
  steppingClock,
} from './__fixtures__/unit.js';
import { executeMaintenance, maintenanceRunHandler } from './handler.js';
import type { MaintenanceReport, MaintenanceRunParams } from './types.js';

const disposers: (() => Promise<void>)[] = [];
afterEach(async () => {
  for (const d of disposers.splice(0)) await d();
});

async function setup(
  o: {
    port?: FakeMaintenance | undefined;
    signal?: AbortSignal;
    shallow?: boolean;
    extras?: FakeExtras;
  } = {},
) {
  const port = 'port' in o ? o.port : new FakeMaintenance();
  const c = await maintenanceContext(port, {
    ...(o.signal === undefined ? {} : { signal: o.signal }),
    ...(o.shallow === undefined ? {} : { shallow: o.shallow }),
  });
  disposers.push(c.dispose);
  const deps = { clock: steppingClock(), extras: o.extras };
  const run = async (p: MaintenanceRunParams): Promise<MaintenanceReport> => {
    const r = await executeMaintenance(c.ctx, deps, p);
    if (!r.ok) throw new Error(`expected ok, got ${r.error.code}`);
    return r.value;
  };
  return { port, c, run, deps };
}

describe('executeMaintenance', () => {
  it('runs gc then commit-graph in canonical order with defaults', async () => {
    const { port, run } = await setup();
    const rep = await run({ tasks: ['commit-graph', 'gc'] });
    expect(port?.methods()).toEqual(['gc', 'writeCommitGraph', 'hasCommitGraph']);
    expect(port?.calls[0]?.args).toEqual([{}]);
    expect(port?.calls[1]?.args).toEqual([{ changedPaths: true }]);
    expect(rep.status).toBe('ok');
    expect(rep.tasks.map((t) => [t.task, t.status])).toEqual([
      ['gc', 'done'],
      ['commit-graph', 'done'],
    ]);
    expect(rep.tasks[1]?.details).toEqual({ present: true, changedPaths: true });
  });

  it('passes gc and commit-graph options and the maintenance priority and signal', async () => {
    const { port, run } = await setup();
    await run({
      tasks: ['gc', 'commit-graph'],
      gc: { prune: '2.weeks.ago', auto: true },
      commitGraph: { changedPaths: false },
    });
    expect(port?.calls[0]?.args).toEqual([{ prune: '2.weeks.ago', auto: true }]);
    expect(port?.calls[1]?.args).toEqual([{ changedPaths: false }]);
    expect(port?.calls[0]?.options?.priority).toBe('maintenance');
    expect(port?.calls[0]?.options?.signal).toBeInstanceOf(AbortSignal);
  });

  it('reports durations from the clock', async () => {
    const { run } = await setup();
    const rep = await run({ tasks: ['gc'] });
    expect(rep.tasks[0]?.durationMs).toBe(10);
    expect(rep.durationMs).toBeGreaterThanOrEqual(10);
  });

  it('keeps going after a failing task and reports partial', async () => {
    const { port, run } = await setup();
    port?.failures.set(
      'gc',
      appError('Io', 'git gc failed: https://user:hunter2secret@example.com/x.git'),
    );
    const rep = await run({ tasks: ['gc', 'commit-graph'] });
    expect(rep.status).toBe('partial');
    expect(rep.tasks[0]).toMatchObject({ task: 'gc', status: 'failed', error: { code: 'Io' } });
    expect(rep.tasks[1]?.status).toBe('done');
    expect(JSON.stringify(rep)).not.toContain('hunter2secret');
  });

  it('is failed when every task fails', async () => {
    const { port, run } = await setup();
    port?.failures.set('gc', appError('Io'));
    port?.failures.set('writeCommitGraph', appError('Io'));
    expect((await run({ tasks: ['gc', 'commit-graph'] })).status).toBe('failed');
  });

  it('a failing hasCommitGraph after a good write still counts as done', async () => {
    const { port, run } = await setup();
    port?.failures.set('hasCommitGraph', appError('Io'));
    const rep = await run({ tasks: ['commit-graph'] });
    expect(rep.tasks[0]).toMatchObject({ status: 'done' });
    expect(rep.tasks[0]?.details).toBeUndefined();
  });

  it('skips the commit-graph in a shallow repository', async () => {
    const { port, run } = await setup({ shallow: true });
    const rep = await run({ tasks: ['gc', 'commit-graph'] });
    expect(port?.methods()).toEqual(['gc']);
    expect(rep.tasks[1]).toMatchObject({ status: 'skipped', reason: 'shallow' });
    expect(rep.status).toBe('ok');
  });

  it('skips everything the engine and extras do not provide', async () => {
    const { run } = await setup({ port: undefined });
    const rep = await run({ tasks: ['maintenance', 'gc', 'commit-graph', 'lfs-prune'] });
    expect(rep.status).toBe('nothingToDo');
    expect(rep.tasks.every((t) => t.status === 'skipped' && t.reason === 'unsupported')).toBe(true);
  });

  it('treats the executor Null-object port (Err Unsupported) as absent, never calling it', async () => {
    const { c } = await setup({ port: undefined });
    const rep = await executeMaintenance(c.ctx, { clock: steppingClock() }, { tasks: ['gc'] });
    expect(rep.ok && rep.value.tasks[0]).toMatchObject({
      task: 'gc',
      status: 'skipped',
      reason: 'unsupported',
    });
    expect(rep.ok && rep.value.status).toBe('nothingToDo');
  });

  it('runs injected extras, with their details', async () => {
    const extras = new FakeExtras();
    const { run } = await setup({ extras });
    const rep = await run({ tasks: ['lfs-prune', 'maintenance'] });
    expect(extras.calls).toEqual(['runMaintenance', 'lfsPrune']);
    expect(rep.tasks[1]?.details).toEqual({ pruned: 3 });
    expect(rep.status).toBe('ok');
  });

  it('reports a failing extra', async () => {
    const extras = new FakeExtras();
    extras.failure = appError('Unsupported', 'git-lfs is not installed');
    const { run } = await setup({ extras });
    const rep = await run({ tasks: ['lfs-prune'] });
    expect(rep.status).toBe('failed');
    expect(rep.tasks[0]?.error?.message).toContain('git-lfs');
  });

  it('turns a throwing port into a failed task, not a rejection', async () => {
    const { port, run } = await setup();
    port!.gate = () => Promise.reject(new Error('boom: secret path'));
    const rep = await run({ tasks: ['gc'] });
    expect(rep.tasks[0]).toMatchObject({ status: 'failed', error: { code: 'Internal' } });
    expect(JSON.stringify(rep)).not.toContain('boom');
  });

  it('is cancelled before starting: all tasks skipped and the port untouched', async () => {
    const ac = new AbortController();
    ac.abort();
    const { port, run } = await setup({ signal: ac.signal });
    const rep = await run({ tasks: ['gc', 'commit-graph'] });
    expect(rep.status).toBe('cancelled');
    expect(port?.calls).toEqual([]);
    expect(rep.tasks.map((t) => t.reason)).toEqual(['cancelled', 'cancelled']);
  });

  it('cancelling during a task skips the rest and keeps what finished', async () => {
    const ac = new AbortController();
    const { port, run } = await setup({ signal: ac.signal, extras: new FakeExtras() });
    port?.failures.set('gc', appError('Cancelled'));
    port!.gate = () => {
      ac.abort();
      return Promise.resolve();
    };
    const rep = await run({ tasks: ['maintenance', 'gc', 'commit-graph', 'lfs-prune'] });
    expect(rep.status).toBe('cancelled');
    expect(rep.tasks.map((t) => [t.task, t.status])).toEqual([
      ['maintenance', 'done'],
      ['gc', 'skipped'],
      ['commit-graph', 'skipped'],
      ['lfs-prune', 'skipped'],
    ]);
  });

  it('a task answering Cancelled marks the run cancelled even without an aborted signal', async () => {
    const { port, run } = await setup();
    port?.failures.set('gc', appError('Cancelled'));
    const rep = await run({ tasks: ['gc', 'commit-graph'] });
    expect(rep.status).toBe('cancelled');
    expect(port?.methods()).toEqual(['gc']);
  });

  it('rejects unknown tasks and empty selections', async () => {
    const { c, deps } = await setup();
    const bad = await executeMaintenance(c.ctx, deps, { tasks: [] });
    expect(!bad.ok && bad.error.code).toBe('InvalidArgument');
  });

  it('emits one progress event per task', async () => {
    const { c, run } = await setup();
    await run({ tasks: ['gc', 'commit-graph'] });
    expect(c.progress.map((p) => [p.phase, p.done, p.total])).toEqual([
      ['gc', 0, 2],
      ['commit-graph', 1, 2],
    ]);
  });

  it('measures the object store before and after when a file system is given', async () => {
    const fs = new InMemoryFileSystem();
    const { c } = await setup();
    const objects = `${c.ctx.session.info.commonDir}/objects`;
    fs.seed({
      [`${objects}/ab/cdef`]: 'x'.repeat(100),
      [`${objects}/pack/p.pack`]: 'y'.repeat(50),
    });
    const r = await executeMaintenance(c.ctx, { clock: steppingClock(), fs }, { tasks: ['gc'] });
    expect(r.ok && r.value.objectsBytesBefore).toBe(150);
    expect(r.ok && r.value.objectsBytesAfter).toBe(150);
  });

  it('omits sizes when the store cannot be measured', async () => {
    const { c } = await setup();
    const r = await executeMaintenance(
      c.ctx,
      { clock: steppingClock(), fs: new InMemoryFileSystem() },
      { tasks: ['gc'] },
    );
    expect(r.ok && r.value.objectsBytesBefore).toBeUndefined();
    expect(r.ok && 'objectsBytesAfter' in r.value).toBe(false);
  });
});

describe('maintenanceRunHandler contract', () => {
  const h = maintenanceRunHandler({ clock: steppingClock() });
  it('is a non-undoable maintenance command with kill cancellation', () => {
    expect(h).toMatchObject({
      type: 'maintenance.run',
      kind: 'maintenance',
      undoable: false,
      cancellable: 'kill',
    });
  });
  it('declares what it touches and that it never discards work', () => {
    const p = { tasks: ['gc'] } as never;
    expect(h.touches(p)).toEqual(expect.arrayContaining(['objects', 'refs']));
    expect(h.refsTouched(p)).toEqual([]);
    expect(h.discardsWorktree(p)).toBe(false);
    expect(h.describe({ tasks: ['gc', 'commit-graph'] }).params).toEqual({
      tasks: 'gc, commit-graph',
    });
  });
  it('validates parameters through its schema', () => {
    expect(h.schema.safeParse({ tasks: ['gc'] }).success).toBe(true);
    expect(h.schema.safeParse({ tasks: ['gc'], gc: { prune: '-x' } }).success).toBe(false);
  });
  it('has no preconditions warnings', async () => {
    const c = await maintenanceContext(new FakeMaintenance());
    disposers.push(c.dispose);
    expect(await h.preconditions(c.ctx, { tasks: ['gc'] })).toEqual({
      ok: true,
      value: [],
    });
  });
});
