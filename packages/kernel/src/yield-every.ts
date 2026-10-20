/**
 * Cooperative time-slicing for long loops on the single core thread (architecture.md §9.6).
 */
import type { TimerSource } from './call-options.js';

/**
 * A time slicer: call `tick()` at every loop boundary; when more than `budgetMs` of `clock`
 * time has passed since the last yield it returns a promise that resolves on a fresh
 * macrotask (`clock.setTimeout(…, 0)`), otherwise `undefined`, so the common path costs one
 * `now()` call and no allocation.
 *
 * ```ts
 * const slicer = yieldEvery(8, clock);
 * for (const x of items) { work(x); const p = slicer.tick(); if (p) await p; }
 * ```
 *
 * Calls made while a yield is pending return the same promise.
 */
export function yieldEvery(
  budgetMs: number,
  clock: TimerSource,
): { tick(): Promise<void> | undefined } {
  let sliceStart = clock.now();
  let pending: Promise<void> | undefined;
  return {
    tick(): Promise<void> | undefined {
      if (pending !== undefined) return pending;
      if (clock.now() - sliceStart < budgetMs) return undefined;
      pending = new Promise<void>((resolve) => {
        clock.setTimeout(() => {
          pending = undefined;
          sliceStart = clock.now();
          resolve();
        }, 0);
      });
      return pending;
    },
  };
}
