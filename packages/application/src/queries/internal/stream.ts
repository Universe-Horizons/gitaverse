/**
 * Reading bounded prefixes of `ResultStream`s.
 */
import { abortReason, err, ok, type Result, type ResultStream } from '@git-averse/kernel';

/**
 * Collects at most `max` records of `stream`, then cancels it (the cancellation is not an
 * error). Iteration stops early when `signal` aborts.
 *
 * @returns the records, or the stream's `Err` when it failed before `max` records arrived;
 *   `Cancelled`/`Timeout` from `signal`.
 */
export async function collect<T>(
  stream: ResultStream<T>,
  max: number,
  signal?: AbortSignal,
): Promise<Result<T[]>> {
  const items: T[] = [];
  if (max <= 0) {
    stream.cancel();
    return ok(items);
  }
  for await (const item of stream) {
    items.push(item);
    if (items.length >= max) break;
  }
  if (signal?.aborted === true) {
    stream.cancel();
    return err(abortReason(signal));
  }
  if (items.length >= max) return ok(items);
  const done = await stream.completion;
  return done.ok ? ok(items) : done;
}
