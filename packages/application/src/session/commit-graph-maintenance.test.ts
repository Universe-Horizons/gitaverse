import { describe, expect, it } from 'vitest';

import { AppError, deferred, err, ok, type AsyncResult } from '@git-averse/kernel';
import type { MaintenancePort } from '@git-averse/ports';
import { scriptedPort } from '@git-averse/testing';

import { makeHarness, makeInfo } from './__fixtures__/harness.js';
import { CommitGraphMaintenance } from './commit-graph-maintenance.js';

async function withMaintenance(port: MaintenancePort, o: { shallow?: boolean } = {}) {
  const h = await makeHarness(o.shallow === true ? { info: makeInfo({ shallow: true }) } : {});
  Object.assign(h.engine, { maintenance: port });
  return h;
}

const failure = (code: 'GitFailed' | 'Cancelled') =>
  AppError.create({ code, message: { key: 'k', fallback: 'f' } });

describe('CommitGraphMaintenance', () => {
  it('reports a present commit-graph without writing', async () => {
    const port = scriptedPort<MaintenancePort>('maintenance');
    port.expectCall('hasCommitGraph').returns(ok({ present: true, changedPaths: true }));
    const h = await withMaintenance(port);
    const m = new CommitGraphMaintenance();
    expect(await m.ensure(h.session)).toEqual(ok('present'));
    port.verifyNoUnexpectedCalls();
    port.verifyAllExpectationsMet();
  });

  it('schedules a background write under the write lock with touches objects', async () => {
    const port = scriptedPort<MaintenancePort>('maintenance');
    port.expectCall('hasCommitGraph').returns(ok({ present: false, changedPaths: false }));
    port.expectCall('writeCommitGraph').returns(ok(undefined));
    const h = await withMaintenance(port);
    const writes: string[] = [];
    h.lock.events.on('writeStart', (e) => writes.push(`start:${e.touches.join()}`));
    h.lock.events.on('writeEnd', (e) => writes.push(`end:${e.touches.join()}`));
    const m = new CommitGraphMaintenance('maintenance');
    expect(m.priority).toBe('maintenance');
    expect(await m.ensure(h.session)).toEqual(ok('scheduled'));
    await m.whenIdle();
    await h.settle();
    const [repo, opts, o] = port.callsTo('writeCommitGraph')[0] ?? [];
    expect(repo).toBe(h.info);
    expect(opts).toEqual({ changedPaths: true });
    expect(o?.priority).toBe('maintenance');
    expect(writes).toEqual(['start:objects', 'end:objects']);
    // writeEnd refreshes the objects area so graph services can switch to topo order.
    expect(h.changed().map((e) => [e.areas, e.cause])).toEqual([[['objects'], 'command']]);
    port.verifyNoUnexpectedCalls();
  });

  it('runs at most one write per session at a time', async () => {
    const gate = deferred<undefined>();
    let writes = 0;
    const h = await withMaintenance({
      hasCommitGraph: async () => ok({ present: false, changedPaths: false }),
      gc: async () => ok(undefined),
      writeCommitGraph: async (): AsyncResult<undefined> => {
        writes++;
        await gate.promise;
        return ok(undefined);
      },
    });
    const m = new CommitGraphMaintenance();
    const [a, b] = await Promise.all([m.ensure(h.session), m.ensure(h.session)]);
    expect(a).toEqual(ok('scheduled'));
    expect(b).toEqual(ok('scheduled'));
    expect(await m.ensure(h.session)).toEqual(ok('scheduled'));
    gate.resolve(undefined);
    await m.whenIdle();
    expect(writes).toBe(1);
    // Once finished, a new ensure checks again.
    expect(await m.ensure(h.session)).toEqual(ok('scheduled'));
    await m.whenIdle();
    expect(writes).toBe(2);
  });

  it('is unsupported without a MaintenancePort or in a shallow repository', async () => {
    const h = await makeHarness();
    const m = new CommitGraphMaintenance();
    expect(await m.ensure(h.session)).toEqual(ok('unsupported'));
    const port = scriptedPort<MaintenancePort>('maintenance');
    const shallow = await withMaintenance(port, { shallow: true });
    expect(await m.ensure(shallow.session)).toEqual(ok('unsupported'));
    port.verifyNoUnexpectedCalls();
  });

  it('returns the probe error', async () => {
    const port = scriptedPort<MaintenancePort>('maintenance');
    port.expectCall('hasCommitGraph').returns(err(failure('Cancelled')));
    const h = await withMaintenance(port);
    const r = await new CommitGraphMaintenance().ensure(h.session, { signal: AbortSignal.abort() });
    expect(r).toEqual(err(failure('Cancelled')));
  });

  it('logs a failed or throwing write and stays usable', async () => {
    const port = scriptedPort<MaintenancePort>('maintenance');
    port
      .expectCall('hasCommitGraph')
      .returns(ok({ present: false, changedPaths: false }))
      .persist();
    port.expectCall('writeCommitGraph').returns(err(failure('GitFailed')));
    port.expectCall('writeCommitGraph').throws(new Error('defect'));
    const h = await withMaintenance(port);
    const m = new CommitGraphMaintenance();
    await m.ensure(h.session);
    await m.whenIdle();
    expect(h.logger.messages('warn')).toContain('commit-graph write failed');
    await m.ensure(h.session);
    await m.whenIdle();
    expect(h.logger.messages('error')).toContain('commit-graph write threw');
    expect(h.lock.state.writer).toBe(false);
  });
});
