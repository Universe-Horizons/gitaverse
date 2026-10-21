import * as fc from 'fast-check';
import { describe, expect, it } from 'vitest';

import { FakeClock } from '../clock/fake-clock.js';

import { eventually } from './eventually.js';
import { interleave } from './interleave.js';

describe('eventually', () => {
  it('resolves immediately when the predicate already holds', async () => {
    let calls = 0;
    await eventually(() => {
      calls++;
      return true;
    });
    expect(calls).toBe(1);
  });

  it('with a FakeClock, advances fake time until timers make the predicate true', async () => {
    const clock = new FakeClock();
    let ready = false;
    clock.setTimeout(() => {
      ready = true;
    }, 1234);
    await eventually(() => ready, { clock });
    expect(ready).toBe(true);
    expect(clock.elapsed).toBeGreaterThanOrEqual(1234);
    expect(clock.elapsed).toBeLessThan(1234 + 10 + 1);
  });

  it('with a FakeClock, times out in fake time with a clear message', async () => {
    const clock = new FakeClock();
    await expect(
      eventually(() => false, { clock, timeoutMs: 100, intervalMs: 30, message: 'cache warm' }),
    ).rejects.toThrow(/condition not met within 100 ms of fake time: cache warm/);
    expect(clock.elapsed).toBe(100);
  });

  it('supports async predicates', async () => {
    const clock = new FakeClock();
    let n = 0;
    await eventually(
      async () => {
        await Promise.resolve();
        return ++n >= 3;
      },
      { clock },
    );
    expect(n).toBe(3);
  });

  it('treats a throwing predicate as not yet and rethrows its last error on timeout', async () => {
    const clock = new FakeClock();
    let n = 0;
    await eventually(
      () => {
        n++;
        expect(n).toBeGreaterThan(2);
        return true;
      },
      { clock },
    );
    await expect(
      eventually(
        () => {
          throw new TypeError('still wrong');
        },
        { clock, timeoutMs: 20 },
      ),
    ).rejects.toThrow('still wrong');
  });

  it('wraps a thrown non-Error value', async () => {
    const clock = new FakeClock();
    await expect(
      eventually(
        () => {
          // eslint-disable-next-line @typescript-eslint/only-throw-error -- the case under test
          throw 'plain string';
        },
        { clock, timeoutMs: 5 },
      ),
    ).rejects.toThrow(/kept failing: plain string/);
    await expect(
      eventually(
        () => {
          // eslint-disable-next-line @typescript-eslint/only-throw-error -- the case under test
          throw { odd: true };
        },
        { clock, timeoutMs: 5 },
      ),
    ).rejects.toThrow(/kept failing: \[object Object\]/);
  });

  it('a predicate that recovers after throwing clears the remembered error', async () => {
    const clock = new FakeClock();
    let n = 0;
    await expect(
      eventually(
        () => {
          n++;
          if (n === 1) throw new Error('first only');
          return false;
        },
        { clock, timeoutMs: 30 },
      ),
    ).rejects.toThrow(/condition not met/);
  });

  it('polls in real time without a clock', async () => {
    let flag = false;
    setTimeout(() => {
      flag = true;
    }, 15);
    await eventually(() => flag, { timeoutMs: 2000, intervalMs: 5 });
    await expect(eventually(() => false, { timeoutMs: 20 })).rejects.toThrow(
      /within 20 ms(?! of fake)/,
    );
  });
});

describe('interleave', () => {
  it('runs every task and explores orders (a racy counter is caught)', async () => {
    const outcomes = new Set<number>();
    await fc.assert(
      fc.asyncProperty(fc.scheduler(), async (s) => {
        let counter = 0;
        const racyIncrement = async (): Promise<void> => {
          const seen = counter;
          await s.schedule(Promise.resolve(), 'yield');
          counter = seen + 1;
        };
        await interleave(s, [racyIncrement, racyIncrement]);
        outcomes.add(counter);
      }),
      { numRuns: 50 },
    );
    // Some interleavings lose an update, others do not.
    expect(outcomes).toEqual(new Set([1, 2]));
  });

  it('a correct implementation holds under every explored interleaving', async () => {
    await fc.assert(
      fc.asyncProperty(fc.scheduler(), async (s) => {
        let counter = 0;
        const atomicIncrement = async (): Promise<void> => {
          await s.schedule(Promise.resolve(), 'yield');
          counter++;
        };
        await interleave(s, [atomicIncrement, atomicIncrement, atomicIncrement]);
        expect(counter).toBe(3);
      }),
      { numRuns: 30 },
    );
  });

  it('rejects with the first failing task after all settled', async () => {
    await fc.assert(
      fc.asyncProperty(fc.scheduler(), async (s) => {
        const done: string[] = [];
        await expect(
          interleave(s, [
            () => Promise.reject(new Error('task 0 failed')),
            async () => {
              await s.schedule(Promise.resolve());
              done.push('task 1');
            },
            () => Promise.reject(new Error('task 2 failed')),
          ]),
        ).rejects.toThrow('task 0 failed');
        expect(done).toEqual(['task 1']);
      }),
      { numRuns: 10 },
    );
  });

  it('accepts an empty task list', async () => {
    await fc.assert(
      fc.asyncProperty(fc.scheduler(), async (s) => {
        await interleave(s, []);
      }),
      { numRuns: 3 },
    );
  });
});
