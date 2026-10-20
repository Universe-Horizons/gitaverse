import * as fc from 'fast-check';
import { describe, expect, it } from 'vitest';

import { deferred, type Deferred } from './deferred.js';
import { ok, type Result } from './result.js';
import { singleFlight } from './single-flight.js';

describe('singleFlight properties', () => {
  it('the underlying call is aborted iff every subscriber aborted before it settled', async () => {
    await fc.assert(
      fc.asyncProperty(
        fc.array(fc.record({ hasSignal: fc.boolean(), aborts: fc.boolean() }), {
          minLength: 1,
          maxLength: 6,
        }),
        fc.scheduler(),
        async (subscribers, s) => {
          const calls: { signal: AbortSignal; result: Deferred<Result<number>> }[] = [];
          const flight = singleFlight(
            (_: string, signal: AbortSignal) => {
              const result = deferred<Result<number>>();
              calls.push({ signal, result });
              return result.promise;
            },
            (k) => k,
          );
          const controllers = subscribers.map(() => new AbortController());
          const outcomes = subscribers.map((sub, i) => {
            const signal = controllers[i]?.signal;
            return flight('k', sub.hasSignal && signal !== undefined ? { signal } : {});
          });
          expect(calls).toHaveLength(1);
          const call = calls[0];
          if (call === undefined) return;

          let settled = false;
          const abortedBeforeSettle = new Set<number>();
          const tasks: Promise<void>[] = subscribers.map((sub, i) =>
            sub.aborts
              ? s.schedule(Promise.resolve(), `abort ${String(i)}`).then(() => {
                  if (!settled && sub.hasSignal) abortedBeforeSettle.add(i);
                  controllers[i]?.abort();
                })
              : Promise.resolve(),
          );
          tasks.push(
            s.schedule(Promise.resolve(), 'settle').then(() => {
              settled = true;
              call.result.resolve(ok(42));
            }),
          );
          await s.waitIdle();
          await Promise.all(tasks);
          const results = await Promise.all(outcomes);

          const everyoneLeft = subscribers.every((_, i) => abortedBeforeSettle.has(i));
          expect(call.signal.aborted).toBe(everyoneLeft);
          results.forEach((r, i) => {
            if (abortedBeforeSettle.has(i)) expect(r.ok).toBe(false);
            else expect(r).toEqual(ok(42));
          });
        },
      ),
    );
  });
});
