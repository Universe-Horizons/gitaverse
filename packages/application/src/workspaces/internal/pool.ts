/** A bounded-concurrency map that stops starting work once a signal aborts. */

/** The outcome slot of one item: it ran, or it was never started because of an abort. */
export type Slot<R> = { readonly ran: true; readonly value: R } | { readonly ran: false };

/**
 * Runs `fn` over `items` with at most `limit` calls in flight, starting items in order.
 *
 * - Results keep the input order.
 * - After `signal` aborts no further item starts (their slot has `ran: false`); calls already in
 *   flight finish on their own (they receive the same signal through their own options).
 * - `fn` should not throw; if it does, the remaining in-flight work is awaited, no new item
 *   starts, and the first exception is re-thrown.
 */
export async function mapPool<T, R>(
  items: readonly T[],
  limit: number,
  fn: (item: T, index: number) => Promise<R>,
  signal?: AbortSignal,
): Promise<readonly Slot<R>[]> {
  const slots: Slot<R>[] = items.map(() => ({ ran: false }));
  let next = 0;
  const failures: unknown[] = [];
  const worker = async (): Promise<void> => {
    for (;;) {
      if (failures.length > 0 || signal?.aborted === true) return;
      const i = next++;
      if (i >= items.length) return;
      try {
        // `i < items.length` was checked above, so the element exists (it may itself be undefined).
        slots[i] = { ran: true, value: await fn(items[i] as T, i) };
      } catch (e: unknown) {
        failures.push(e);
        return;
      }
    }
  };
  const workers = Math.max(1, Math.min(Math.floor(limit) || 1, items.length));
  await Promise.all(Array.from({ length: workers }, () => worker()));
  if (failures.length > 0) throw failures[0];
  return slots;
}

/** Clamps a requested concurrency into `1..max`, falling back to `fallback`. */
export function clampConcurrency(
  requested: number | undefined,
  fallback: number,
  max = 16,
): number {
  const v = requested ?? fallback;
  if (!Number.isFinite(v)) return Math.max(1, Math.min(fallback, max));
  return Math.max(1, Math.min(Math.floor(v), max));
}
