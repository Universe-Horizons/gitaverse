import { describe, expect, it } from 'vitest';

import { deferred, ok, type AsyncResult, type Result } from '@git-averse/kernel';
import { FakeClock, FakeMetrics, RecordingLogger } from '@git-averse/testing';

import { lockHoldMetric, lockPreemptedMetric, SessionRepoLock } from './repo-lock.js';

function makeLock() {
  const clock = new FakeClock();
  const metrics = new FakeMetrics();
  const logger = new RecordingLogger();
  const lock = new SessionRepoLock({ clock, metrics, logger });
  return { clock, metrics, logger, lock };
}

async function flush(): Promise<void> {
  for (let i = 0; i < 10; i++) await Promise.resolve();
}

/** A body that waits until `gate` resolves, recording when it ran. */
function gated<T>(log: string[], name: string, value: T) {
  const gate = deferred<undefined>();
  const fn = async (): AsyncResult<T> => {
    log.push(`${name}:start`);
    await gate.promise;
    log.push(`${name}:end`);
    return ok(value);
  };
  return {
    fn,
    open: () => {
      gate.resolve(undefined);
    },
  };
}

describe('SessionRepoLock', () => {
  describe('writer priority', () => {
    it('a queued writer goes before readers that arrived after it', async () => {
      const { lock } = makeLock();
      const log: string[] = [];
      const w1 = gated(log, 'w1', 1);
      const r = gated(log, 'r', 2);
      const w2 = gated(log, 'w2', 3);
      const p1 = lock.write(w1.fn, { touches: ['refs'] });
      await flush();
      const pr = lock.snapshotRead(r.fn);
      const p2 = lock.write(w2.fn, { touches: ['head'] });
      await flush();
      expect(lock.state).toEqual({ readers: 0, writer: true, queued: 2 });
      w1.open();
      await flush();
      expect(log).toEqual(['w1:start', 'w1:end', 'w2:start']);
      w2.open();
      await flush();
      expect(log).toEqual(['w1:start', 'w1:end', 'w2:start', 'w2:end', 'r:start']);
      r.open();
      expect(await Promise.all([p1, pr, p2])).toEqual([ok(1), ok(2), ok(3)]);
      expect(lock.state).toEqual({ readers: 0, writer: false, queued: 0 });
    });

    it('writers are served FIFO', async () => {
      const { lock } = makeLock();
      const order: number[] = [];
      const blocker = gated([], 'b', 0);
      const first = lock.write(blocker.fn, { touches: [] });
      const writes = [1, 2, 3].map((n) =>
        lock.write(
          async () => {
            order.push(n);
            return ok(n);
          },
          { touches: [] },
        ),
      );
      blocker.open();
      await Promise.all([first, ...writes]);
      expect(order).toEqual([1, 2, 3]);
    });

    it('a writer never waits for a snapshot read', async () => {
      const { lock } = makeLock();
      const log: string[] = [];
      const r = gated(log, 'r', 'tips');
      const pr = lock.snapshotRead(r.fn);
      await flush();
      const w = lock.write(
        async () => {
          log.push('w');
          return ok('done');
        },
        { touches: ['refs'] },
      );
      expect(await w).toEqual(ok('done'));
      expect(log).toEqual(['r:start', 'w']);
      r.open();
      expect(await pr).toEqual(ok('tips'));
    });

    it('readers that arrive while a writer waits for preempted reads queue behind it', async () => {
      const { lock } = makeLock();
      const log: string[] = [];
      let attempts = 0;
      const stuck = deferred<undefined>();
      const wt = lock.worktreeRead(async (signal) => {
        attempts++;
        if (attempts === 1) {
          // Ignores the preemption until released, like a git process being killed slowly.
          await stuck.promise;
          log.push(`wt:aborted=${String(signal.aborted)}`);
          return ok('torn');
        }
        log.push('wt:rerun');
        return ok('fresh');
      });
      await flush();
      const w = lock.write(
        async () => {
          log.push('w');
          return ok(undefined);
        },
        { touches: ['index'] },
      );
      const s = lock.snapshotRead(async () => {
        log.push('s');
        return ok(undefined);
      });
      await flush();
      // The writer waits for the preempted read; the snapshot read waits for the writer.
      expect(log).toEqual([]);
      stuck.resolve(undefined);
      await Promise.all([w, s]);
      expect(await wt).toEqual(ok('fresh'));
      expect(log).toEqual(['wt:aborted=true', 'w', 's', 'wt:rerun']);
    });
  });

  describe('snapshot reads', () => {
    it('hold the lock only while resolving, not while the caller streams', async () => {
      const { lock, clock, metrics } = makeLock();
      const sleep = (ms: number) =>
        new Promise<void>((resolve) => {
          clock.setTimeout(resolve, ms);
        });
      const statesWhileStreaming: number[] = [];
      const task = (async () => {
        const tips = await lock.snapshotRead(async () => {
          await sleep(50);
          return ok(['abc']);
        });
        // The caller now streams objects for 500 ms outside the lock.
        for (let i = 0; i < 5; i++) {
          statesWhileStreaming.push(lock.state.readers);
          await sleep(100);
        }
        return tips;
      })();
      await flush();
      await clock.advance(1000);
      expect(await task).toEqual(ok(['abc']));
      expect(metrics.histogramValues(lockHoldMetric, { class: 'snapshot' })).toEqual([50]);
      expect(statesWhileStreaming).toEqual([0, 0, 0, 0, 0]);
    });

    it('several snapshot reads run concurrently', async () => {
      const { lock } = makeLock();
      const a = gated([], 'a', 1);
      const b = gated([], 'b', 2);
      const pa = lock.snapshotRead(a.fn);
      const pb = lock.snapshotRead(b.fn);
      await flush();
      expect(lock.state.readers).toBe(2);
      a.open();
      b.open();
      expect(await Promise.all([pa, pb])).toEqual([ok(1), ok(2)]);
    });

    it('a rejection releases the lock and propagates', async () => {
      const { lock } = makeLock();
      await expect(lock.snapshotRead(() => Promise.reject(new Error('defect')))).rejects.toThrow(
        'defect',
      );
      expect(lock.state).toEqual({ readers: 0, writer: false, queued: 0 });
    });
  });

  describe('worktree reads', () => {
    it('are aborted when a writer arrives and re-run after it', async () => {
      const { lock, metrics } = makeLock();
      const log: string[] = [];
      const signals: AbortSignal[] = [];
      const read = lock.worktreeRead(async (signal) => {
        signals.push(signal);
        log.push(`read:${String(signals.length)}`);
        if (signals.length === 1) {
          await new Promise<void>((resolve) => {
            signal.addEventListener('abort', () => {
              resolve();
            });
          });
          return ok('torn');
        }
        return ok('fresh');
      });
      await flush();
      const write = lock.write(
        async () => {
          log.push('write');
          return ok(undefined);
        },
        { touches: ['index'] },
      );
      expect(await read).toEqual(ok('fresh'));
      await write;
      expect(log).toEqual(['read:1', 'write', 'read:2']);
      const reason: unknown = signals[0]?.reason;
      expect(reason).toMatchObject({ code: 'Stale' });
      expect(metrics.counterValue(lockPreemptedMetric)).toBe(1);
    });

    it('are not re-run when the caller itself cancelled', async () => {
      const { lock } = makeLock();
      const controller = new AbortController();
      let calls = 0;
      const read = lock.worktreeRead(
        async (signal) => {
          calls++;
          await new Promise<void>((resolve) => {
            signal.addEventListener('abort', () => {
              resolve();
            });
          });
          return ok('partial');
        },
        { signal: controller.signal },
      );
      await flush();
      controller.abort();
      expect(await read).toEqual(ok('partial'));
      expect(calls).toBe(1);
    });

    it('a writer that is itself cancelled while waiting for a preempted read lets readers go', async () => {
      const { lock } = makeLock();
      const stuck = deferred<undefined>();
      let attempts = 0;
      const wt = lock.worktreeRead(async () => {
        attempts++;
        if (attempts === 1) await stuck.promise;
        return ok(attempts);
      });
      await flush();
      const controller = new AbortController();
      const w = lock.write(async () => ok('never'), {
        touches: [],
        signal: controller.signal,
      });
      await flush();
      controller.abort();
      const wr = await w;
      expect(wr.ok).toBe(false);
      stuck.resolve(undefined);
      // Preempted once (the writer arrived), so it re-ran.
      expect(await wt).toEqual(ok(2));
      expect(lock.state).toEqual({ readers: 0, writer: false, queued: 0 });
    });
  });

  describe('cancellation', () => {
    it('cancelling a queued reader leaves the state consistent', async () => {
      const { lock } = makeLock();
      const w = gated([], 'w', 0);
      const pw = lock.write(w.fn, { touches: [] });
      const controller = new AbortController();
      let ran = false;
      const pr = lock.worktreeRead(
        async () => {
          ran = true;
          return ok(1);
        },
        { signal: controller.signal },
      );
      await flush();
      expect(lock.state.queued).toBe(1);
      controller.abort();
      const r: Result<number> = await pr;
      expect(r.ok).toBe(false);
      if (!r.ok) expect(r.error.code).toBe('Cancelled');
      expect(lock.state).toEqual({ readers: 0, writer: true, queued: 0 });
      w.open();
      await pw;
      expect(ran).toBe(false);
      expect(await lock.snapshotRead(async () => ok('after'))).toEqual(ok('after'));
    });

    it('cancelling a queued writer releases the readers behind it', async () => {
      const { lock } = makeLock();
      const stuck = deferred<undefined>();
      const wt = lock.worktreeRead(async () => {
        await stuck.promise;
        return ok('x');
      });
      await flush();
      const controller = new AbortController();
      const pw = lock.write(async () => ok('w'), { touches: [], signal: controller.signal });
      const ps = lock.snapshotRead(async () => ok('s'));
      await flush();
      expect(lock.state.queued).toBe(2);
      controller.abort();
      expect(await ps).toEqual(ok('s'));
      expect((await pw).ok).toBe(false);
      stuck.resolve(undefined);
      await wt;
      expect(lock.state).toEqual({ readers: 0, writer: false, queued: 0 });
    });

    it('an already aborted signal never queues', async () => {
      const { lock } = makeLock();
      const controller = new AbortController();
      controller.abort();
      let ran = false;
      const body = async () => {
        ran = true;
        return ok(1);
      };
      for (const r of [
        await lock.snapshotRead(body, { signal: controller.signal }),
        await lock.worktreeRead(body, { signal: controller.signal }),
        await lock.write(body, { touches: [], signal: controller.signal }),
      ]) {
        expect(r.ok).toBe(false);
        if (!r.ok) expect(r.error.code).toBe('Cancelled');
      }
      expect(ran).toBe(false);
      expect(lock.state.queued).toBe(0);
    });

    it('timeoutMs while queued returns Timeout', async () => {
      const { lock, clock } = makeLock();
      const w = gated([], 'w', 0);
      const pw = lock.write(w.fn, { touches: [] });
      const pr = lock.snapshotRead(async () => ok(1), { timeoutMs: 100 });
      await clock.advance(100);
      const r = await pr;
      expect(r.ok).toBe(false);
      if (!r.ok) expect(r.error.code).toBe('Timeout');
      expect(lock.state.queued).toBe(0);
      w.open();
      await pw;
    });

    it('timeoutMs while running aborts the signal handed to fn', async () => {
      const { lock, clock } = makeLock();
      let seen: AbortSignal | undefined;
      const p = lock.write(
        async (signal) => {
          seen = signal;
          await new Promise<void>((resolve) => {
            clock.setTimeout(resolve, 500);
          });
          return ok(signal.aborted);
        },
        { touches: [], timeoutMs: 100 },
      );
      await flush();
      await clock.advance(500);
      expect(await p).toEqual(ok(true));
      expect(seen?.aborted).toBe(true);
    });
  });

  describe('write events', () => {
    it('emits writeStart and writeEnd in order with the touches', async () => {
      const { lock } = makeLock();
      const events: string[] = [];
      lock.events.on('writeStart', (e) => events.push(`start:${e.touches.join(',')}`));
      lock.events.on('writeEnd', (e) => events.push(`end:${e.touches.join(',')}`));
      await lock.write(
        async () => {
          events.push('fn');
          expect(lock.state.writer).toBe(true);
          return ok(undefined);
        },
        { touches: ['head', 'refs'] },
      );
      expect(events).toEqual(['start:head,refs', 'fn', 'end:head,refs']);
    });

    it('emits writeEnd when fn fails or throws, and the lock is free afterwards', async () => {
      const { lock } = makeLock();
      const events: string[] = [];
      lock.events.on('writeStart', () => events.push('start'));
      lock.events.on('writeEnd', () => events.push('end'));
      const failed = await lock.write(
        async () => ({ ok: false as const, error: { code: 'GitFailed' } as never }),
        { touches: [] },
      );
      expect(failed.ok).toBe(false);
      await expect(
        lock.write(() => Promise.reject(new Error('boom')), { touches: [] }),
      ).rejects.toThrow('boom');
      expect(events).toEqual(['start', 'end', 'start', 'end']);
      expect(lock.state).toEqual({ readers: 0, writer: false, queued: 0 });
      expect(await lock.write(async () => ok('next'), { touches: [] })).toEqual(ok('next'));
    });

    it('writeEnd is emitted before the next writer starts', async () => {
      const { lock } = makeLock();
      const events: string[] = [];
      lock.events.on('writeStart', (e) => events.push(`start:${e.touches.join()}`));
      lock.events.on('writeEnd', (e) => events.push(`end:${e.touches.join()}`));
      const a = gated([], 'a', 0);
      const pa = lock.write(a.fn, { touches: ['refs'] });
      const pb = lock.write(async () => ok(0), { touches: ['head'] });
      a.open();
      await Promise.all([pa, pb]);
      expect(events).toEqual(['start:refs', 'end:refs', 'start:head', 'end:head']);
    });

    it('a cancelled queued writer emits nothing', async () => {
      const { lock } = makeLock();
      const events: string[] = [];
      lock.events.on('writeStart', () => events.push('start'));
      const w = gated([], 'w', 0);
      const pw = lock.write(w.fn, { touches: [] });
      const controller = new AbortController();
      const pc = lock.write(async () => ok(1), { touches: [], signal: controller.signal });
      await flush();
      controller.abort();
      await pc;
      w.open();
      await pw;
      expect(events).toEqual(['start']);
    });

    it('a throwing listener is logged and does not break the lock', async () => {
      const { lock, logger } = makeLock();
      lock.events.on('writeStart', () => {
        throw new Error('listener defect');
      });
      expect(await lock.write(async () => ok(7), { touches: [] })).toEqual(ok(7));
      expect(logger.messages('error')).toContain('repo lock listener threw');
      expect(lock.state.writer).toBe(false);
    });

    it('records hold time per class', async () => {
      const { lock, clock, metrics } = makeLock();
      const p = lock.write(
        async () => {
          await new Promise<void>((resolve) => {
            clock.setTimeout(resolve, 30);
          });
          return ok(undefined);
        },
        { touches: [] },
      );
      await flush();
      await clock.advance(30);
      await p;
      await lock.worktreeRead(async () => ok(undefined));
      expect(metrics.histogramValues(lockHoldMetric, { class: 'write' })).toEqual([30]);
      expect(metrics.histogramValues(lockHoldMetric, { class: 'worktree' })).toEqual([0]);
    });
  });
});
