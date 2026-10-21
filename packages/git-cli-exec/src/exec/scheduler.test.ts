import { describe, expect, it } from 'vitest';

import { AbortedError, type Priority, type Release } from '@git-averse/kernel';
import { FakeClock, FakeEnv, FakeMetrics } from '@git-averse/testing';

import { expectPending, settle } from '../__fixtures__/helpers.js';

import {
  ProcessScheduler,
  defaultMaxConcurrent,
  type ProcessSchedulerOptions,
} from './scheduler.js';

function make(o: Partial<ProcessSchedulerOptions> = {}): {
  s: ProcessScheduler;
  clock: FakeClock;
  metrics: FakeMetrics;
} {
  const clock = new FakeClock();
  const metrics = new FakeMetrics();
  const s = new ProcessScheduler({
    maxConcurrent: 2,
    reservedInteractive: 0,
    perRepoMax: 8,
    clock,
    metrics,
    ...o,
  });
  return { s, clock, metrics };
}

/** Records the order in which acquisitions are granted. */
function tracker(s: ProcessScheduler): {
  order: string[];
  req: (
    name: string,
    priority: Priority,
    repoId?: string,
    signal?: AbortSignal,
  ) => Promise<Release>;
} {
  const order: string[] = [];
  return {
    order,
    req: (name, priority, repoId, signal) => {
      const p = s.acquire({ priority, ...(repoId === undefined ? {} : { repoId }) }, signal);
      void p.then(
        () => order.push(name),
        () => undefined,
      );
      return p;
    },
  };
}

describe('ProcessScheduler', () => {
  it('grants immediately up to maxConcurrent, then queues', async () => {
    const { s } = make();
    const a = await s.acquire({ priority: 'visible' });
    await s.acquire({ priority: 'visible' });
    const c = s.acquire({ priority: 'visible' });
    await expectPending(c);
    expect(s.stats).toMatchObject({ running: 2, queued: 1 });
    a.release();
    await c;
    expect(s.stats).toMatchObject({ running: 2, queued: 0, granted: 3 });
  });

  it('release is idempotent', async () => {
    const { s } = make({ maxConcurrent: 1 });
    const a = await s.acquire({ priority: 'visible' });
    a.release();
    a.release();
    expect(s.stats.running).toBe(0);
    await s.acquire({ priority: 'visible' });
    expect(s.stats.running).toBe(1);
  });

  it('serves queued work by class: interactive > visible > background > maintenance', async () => {
    const { s } = make({ maxConcurrent: 1, agingMs: 1_000_000 });
    const t = tracker(s);
    const first = await s.acquire({ priority: 'visible' });
    const reqs = [
      t.req('m', 'maintenance'),
      t.req('b', 'background'),
      t.req('v', 'visible'),
      t.req('i', 'interactive'),
    ];
    const names = ['m', 'b', 'v', 'i'];
    first.release();
    for (let k = 0; k < 4; k++) {
      await settle();
      expect(t.order).toHaveLength(k + 1);
      const name = t.order[k] ?? '';
      (await (reqs[names.indexOf(name)] ?? Promise.reject(new Error(name)))).release();
    }
    expect(t.order).toEqual(['i', 'v', 'b', 'm']);
  });

  it('queued background work is preempted by interactive work that arrives later', async () => {
    const { s } = make({ maxConcurrent: 2 });
    const t = tracker(s);
    const a = await t.req('a', 'background');
    const b = await t.req('b', 'background');
    void t.req('c', 'background');
    void t.req('i', 'interactive');
    await settle();
    a.release();
    await settle();
    expect(t.order).toEqual(['a', 'b', 'i']);
    b.release();
    await settle();
    expect(t.order).toEqual(['a', 'b', 'i', 'c']);
  });

  it('keeps reserved slots for interactive work only', async () => {
    const { s } = make({ maxConcurrent: 3, reservedInteractive: 1 });
    await s.acquire({ priority: 'visible' });
    await s.acquire({ priority: 'background' });
    const third = s.acquire({ priority: 'visible' });
    await expectPending(third);
    const i = await s.acquire({ priority: 'interactive' });
    expect(s.stats.runningByPriority).toEqual({
      interactive: 1,
      visible: 1,
      background: 1,
      maintenance: 0,
    });
    i.release();
    await expectPending(third);
  });

  it('interactive work can use every slot', async () => {
    const { s } = make({ maxConcurrent: 3, reservedInteractive: 1 });
    await s.acquire({ priority: 'interactive' });
    await s.acquire({ priority: 'interactive' });
    await s.acquire({ priority: 'interactive' });
    expect(s.stats.running).toBe(3);
  });

  it('ages waiting background work ahead of newer visible work after the threshold', async () => {
    const { s, clock } = make({ maxConcurrent: 1, agingMs: 1000 });
    const t = tracker(s);
    const hold = await s.acquire({ priority: 'visible' });
    void t.req('bg', 'background');
    await clock.advance(999);
    void t.req('v1', 'visible');
    hold.release();
    await settle();
    // Not aged yet (999 ms): visible first.
    expect(t.order).toEqual(['v1']);
    expect(s.stats.promoted).toBe(0);

    const { s: s2, clock: clock2 } = make({ maxConcurrent: 1, agingMs: 1000 });
    const t2 = tracker(s2);
    const hold2 = await s2.acquire({ priority: 'visible' });
    void t2.req('bg', 'background');
    await clock2.advance(1000);
    void t2.req('v1', 'visible');
    hold2.release();
    await settle();
    // Aged one class (background → visible) and older: served first.
    expect(t2.order).toEqual(['bg']);
    expect(s2.stats.promoted).toBe(1);
  });

  it('aging never lets lower classes overtake interactive work or use reserved slots', async () => {
    const { s, clock } = make({ maxConcurrent: 2, reservedInteractive: 1, agingMs: 10 });
    const t = tracker(s);
    const v = await s.acquire({ priority: 'visible' });
    const i0 = await s.acquire({ priority: 'interactive' });
    void t.req('m', 'maintenance');
    await clock.advance(10_000);
    void t.req('i', 'interactive');
    i0.release();
    await settle();
    expect(t.order).toEqual(['i']);
    v.release();
    await settle();
    expect(t.order).toEqual(['i', 'm']);
  });

  it('enforces the per-repository quota without blocking other repositories', async () => {
    const { s } = make({ maxConcurrent: 4, perRepoMax: 1 });
    const t = tracker(s);
    const a1 = await t.req('a1', 'visible', 'A');
    const a2 = t.req('a2', 'visible', 'A');
    void t.req('b1', 'visible', 'B');
    await settle();
    expect(t.order).toEqual(['a1', 'b1']);
    await expectPending(a2);
    a1.release();
    await a2;
    expect(t.order).toEqual(['a1', 'b1', 'a2']);
  });

  it('caps maintenance by its class quota', async () => {
    const { s } = make({ maxConcurrent: 4, reservedInteractive: 0 });
    await s.acquire({ priority: 'maintenance' });
    await s.acquire({ priority: 'maintenance' });
    const third = s.acquire({ priority: 'maintenance' });
    await expectPending(third);
    await s.acquire({ priority: 'background' });
    expect(s.stats.runningByPriority.maintenance).toBe(2);
  });

  it('honours explicit class caps', async () => {
    const { s } = make({ maxConcurrent: 4, classMax: { background: 1 } });
    await s.acquire({ priority: 'background' });
    await expectPending(s.acquire({ priority: 'background' }));
  });

  it('cancel while queued rejects with Cancelled and never grants', async () => {
    const { s, metrics } = make({ maxConcurrent: 1 });
    const hold = await s.acquire({ priority: 'visible' });
    const ac = new AbortController();
    const p = s.acquire({ priority: 'visible' }, ac.signal);
    ac.abort();
    await expect(p).rejects.toBeInstanceOf(AbortedError);
    await p.catch((e: unknown) => {
      expect(e instanceof AbortedError && e.error.code).toBe('Cancelled');
    });
    expect(s.stats).toMatchObject({ queued: 0, cancelled: 1 });
    hold.release();
    expect(s.stats.running).toBe(0);
    expect(metrics.counterValue('git.scheduler.cancelled', { priority: 'visible' })).toBe(1);
  });

  it('an already aborted signal is rejected without queueing', async () => {
    const { s } = make();
    const p = s.acquire({ priority: 'visible' }, AbortSignal.abort());
    await expect(p).rejects.toBeInstanceOf(AbortedError);
    expect(s.stats).toMatchObject({ queued: 0, granted: 0, cancelled: 1 });
  });

  it('a cancelled waiter frees the head of the queue for others', async () => {
    const { s } = make({ maxConcurrent: 2, perRepoMax: 1 });
    const t = tracker(s);
    const a1 = await t.req('a1', 'visible', 'A');
    await t.req('x', 'visible');
    const ac = new AbortController();
    const a2 = t.req('a2', 'visible', 'A', ac.signal);
    const b = t.req('b', 'visible', 'B');
    ac.abort();
    await expect(a2).rejects.toBeInstanceOf(AbortedError);
    a1.release();
    await b;
    expect(t.order).toEqual(['a1', 'x', 'b']);
  });

  it('reports stats and wait-time metrics', async () => {
    const { s, clock, metrics } = make({ maxConcurrent: 1 });
    const a = await s.acquire({ priority: 'visible' });
    const q = s.acquire({ priority: 'background' });
    expect(s.stats.queuedByPriority).toEqual({
      interactive: 0,
      visible: 0,
      background: 1,
      maintenance: 0,
    });
    await clock.advance(250);
    a.release();
    await q;
    expect(metrics.histogramValues('git.scheduler.wait_ms', { priority: 'background' })).toEqual([
      250,
    ]);
    expect(s.stats.maxQueueDepth).toBe(1);
    expect(Object.isFrozen(s.stats)).toBe(true);
  });

  it('validates its options', () => {
    const base = { clock: new FakeClock(), metrics: new FakeMetrics(), perRepoMax: 1 };
    expect(
      () => new ProcessScheduler({ ...base, maxConcurrent: 0, reservedInteractive: 0 }),
    ).toThrow(RangeError);
    expect(
      () => new ProcessScheduler({ ...base, maxConcurrent: 2, reservedInteractive: 2 }),
    ).toThrow(RangeError);
    expect(
      () => new ProcessScheduler({ ...base, maxConcurrent: 2, reservedInteractive: -1 }),
    ).toThrow(RangeError);
    expect(
      () =>
        new ProcessScheduler({ ...base, maxConcurrent: 2, reservedInteractive: 0, perRepoMax: 0 }),
    ).toThrow(RangeError);
    expect(
      () => new ProcessScheduler({ ...base, maxConcurrent: 2, reservedInteractive: 0, agingMs: 0 }),
    ).toThrow(RangeError);
    expect(
      () =>
        new ProcessScheduler({
          ...base,
          maxConcurrent: 2,
          reservedInteractive: 0,
          classMax: { visible: 0 },
        }),
    ).toThrow(RangeError);
  });
});

describe('defaultMaxConcurrent', () => {
  it('is clamp(cpus - 1, 2, 8) on POSIX', () => {
    expect(defaultMaxConcurrent(new FakeEnv({ platform: 'linux', cpuCount: 1 }))).toBe(2);
    expect(defaultMaxConcurrent(new FakeEnv({ platform: 'linux', cpuCount: 4 }))).toBe(3);
    expect(defaultMaxConcurrent(new FakeEnv({ platform: 'darwin', cpuCount: 32 }))).toBe(8);
  });

  it('is clamp(cpus / 2, 2, 4) on Windows', () => {
    expect(defaultMaxConcurrent(new FakeEnv({ platform: 'win32', cpuCount: 2 }))).toBe(2);
    expect(defaultMaxConcurrent(new FakeEnv({ platform: 'win32', cpuCount: 7 }))).toBe(3);
    expect(defaultMaxConcurrent(new FakeEnv({ platform: 'win32', cpuCount: 64 }))).toBe(4);
  });
});
