/** Runs concurrent tasks under a fast-check scheduler, so every interleaving can be explored. */
import type { Scheduler } from 'fast-check';

/**
 * Starts each task through `scheduler` (from `fc.scheduler()`), lets the scheduler pick the
 * order of the starts and of everything the tasks schedule themselves, and resolves once all
 * tasks settled. Rejects with the first task failure (in task order) after all have settled.
 *
 * @example
 * await fc.assert(fc.asyncProperty(fc.scheduler(), async (s) => {
 *   await interleave(s, [() => cache.read(), () => cache.invalidate()]);
 *   expect(cache.state()).toEqual(fresh());
 * }));
 */
export async function interleave(
  scheduler: Scheduler,
  tasks: readonly (() => Promise<void>)[],
): Promise<void> {
  const running = tasks.map((task, i) =>
    scheduler.schedule(Promise.resolve(), `task ${String(i)}`).then(() => task()),
  );
  const settled = await scheduler.waitFor(Promise.allSettled(running));
  await scheduler.waitIdle();
  for (const r of settled) if (r.status === 'rejected') throw r.reason;
}
