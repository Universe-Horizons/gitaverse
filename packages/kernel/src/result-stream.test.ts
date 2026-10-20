import { describe, expect, it, vi } from 'vitest';

import { flushMicrotasks } from './__fixtures__/manual-clock.js';
import { AppError } from './errors.js';
import { createResultStream, type ResultStream, type StreamSummary } from './result-stream.js';
import { err, ok, type Result } from './result.js';
import { throwIfAborted } from './signals.js';

const summary = (count: number, partial = false): Result<StreamSummary> => ok({ count, partial });

async function collect<T>(stream: ResultStream<T>): Promise<T[]> {
  const out: T[] = [];
  for await (const x of stream) out.push(x);
  return out;
}

function fromArray<T>(items: readonly T[]): ResultStream<T> {
  return createResultStream<T>(async (push, signal) => {
    let n = 0;
    for (const item of items) {
      if (signal.aborted) return err(AppError.cancelled());
      await push(item);
      n++;
    }
    return summary(n);
  });
}

describe('createResultStream: happy path', () => {
  it('yields every record in order and completes with the summary', async () => {
    const s = fromArray([1, 2, 3]);
    expect(await collect(s)).toEqual([1, 2, 3]);
    expect(await s.completion).toEqual(summary(3));
  });

  it('handles an empty producer', async () => {
    const s = fromArray<number>([]);
    expect(await collect(s)).toEqual([]);
    expect(await s.completion).toEqual(summary(0));
  });

  it('streams a huge input with bounded buffering', async () => {
    let maxAhead = 0;
    let pushed = 0;
    let taken = 0;
    const s = createResultStream<number>(async (push) => {
      for (let i = 0; i < 50_000; i++) {
        pushed++;
        maxAhead = Math.max(maxAhead, pushed - taken);
        await push(i);
      }
      return summary(50_000);
    });
    let sum = 0;
    for await (const x of s) {
      taken++;
      sum += x;
    }
    expect(sum).toBe((50_000 * 49_999) / 2);
    expect(maxAhead).toBeLessThanOrEqual(2);
    expect(await s.completion).toEqual(summary(50_000));
  });

  it('starts lazily on the first next()', async () => {
    const producer = vi.fn(async () => summary(0));
    const s = createResultStream<number>(producer);
    await flushMicrotasks();
    expect(producer).not.toHaveBeenCalled();
    await collect(s);
    expect(producer).toHaveBeenCalledTimes(1);
  });

  it('applies back-pressure: push resolves only when the consumer takes the record', async () => {
    const events: string[] = [];
    const s = createResultStream<string>(async (push) => {
      events.push('push a');
      await push('a');
      events.push('a taken');
      await push('b');
      events.push('b taken');
      return summary(2);
    });
    const it = s[Symbol.asyncIterator]();
    expect(await it.next()).toEqual({ done: false, value: 'a' });
    await flushMicrotasks();
    expect(events).toEqual(['push a', 'a taken']);
    expect(await it.next()).toEqual({ done: false, value: 'b' });
    await flushMicrotasks();
    expect(events).toEqual(['push a', 'a taken', 'b taken']);
    expect(await it.next()).toEqual({ done: true, value: undefined });
  });

  it('delivers records pushed without awaiting, then ends', async () => {
    const s = createResultStream<number>(async (push) => {
      void push(1);
      void push(2);
      void push(3);
      return summary(3);
    });
    expect(await collect(s)).toEqual([1, 2, 3]);
    expect(await s.completion).toEqual(summary(3));
  });

  it('supports concurrent next() calls', async () => {
    const s = fromArray(['x', 'y']);
    const it = s[Symbol.asyncIterator]();
    const [a, b, c] = await Promise.all([it.next(), it.next(), it.next()]);
    expect([a, b, c]).toEqual([
      { done: false, value: 'x' },
      { done: false, value: 'y' },
      { done: true, value: undefined },
    ]);
  });

  it('keeps returning done after the end', async () => {
    const s = fromArray([1]);
    const it = s[Symbol.asyncIterator]();
    await it.next();
    expect(await it.next()).toEqual({ done: true, value: undefined });
    expect(await it.next()).toEqual({ done: true, value: undefined });
  });

  it('passes the producer summary through (partial: true)', async () => {
    const s = createResultStream<number>(async (push) => {
      await push(1);
      return summary(1, true);
    });
    await collect(s);
    expect(await s.completion).toEqual(summary(1, true));
  });
});

describe('createResultStream: errors', () => {
  it('stops on Err and marks partial with the delivered count', async () => {
    const failure = AppError.create({ code: 'ParseError', message: { key: 'p', fallback: 'p' } });
    const s = createResultStream<number>(async (push) => {
      await push(1);
      await push(2);
      return err(failure);
    });
    expect(await collect(s)).toEqual([1, 2]);
    const c = await s.completion;
    expect(c.ok).toBe(false);
    if (c.ok) return;
    expect(c.error.code).toBe('ParseError');
    expect(c.error.details['partial']).toBe(true);
    expect(c.error.details['count']).toBe(2);
  });

  it('reports partial: false when nothing was delivered', async () => {
    const s = createResultStream<number>(async () =>
      err(AppError.create({ code: 'NotARepository', message: { key: 'n', fallback: 'n' } })),
    );
    expect(await collect(s)).toEqual([]);
    const c = await s.completion;
    expect(c.ok ? undefined : c.error.details).toEqual({ partial: false, count: 0 });
  });

  it('keeps partial/count supplied by the producer and preserves cause and retryable', async () => {
    const cause = new Error('io');
    const failure = AppError.create({
      code: 'Io',
      message: { key: 'io', fallback: 'io' },
      retryable: true,
      cause,
    });
    const s = createResultStream<number>(async () => err(failure));
    await collect(s);
    const c = await s.completion;
    expect(c.ok ? undefined : c.error.retryable).toBe(true);
    expect(c.ok ? undefined : (c.error.cause as Error).message).toBe('io');

    const own = AppError.create({
      code: 'Io',
      message: { key: 'io', fallback: 'io' },
      details: { partial: true, count: 7 },
    });
    const s2 = createResultStream<number>(async () => err(own));
    await collect(s2);
    expect(await s2.completion).toEqual(err(own));
  });

  it('drops records queued without awaiting when the producer fails', async () => {
    const s = createResultStream<number>(async (push) => {
      await push(1);
      void push(2);
      void push(3);
      return err(AppError.create({ code: 'Io', message: { key: 'io', fallback: 'io' } }));
    });
    const it = s[Symbol.asyncIterator]();
    expect(await it.next()).toEqual({ done: false, value: 1 });
    await flushMicrotasks();
    expect(await it.next()).toEqual({ done: true, value: undefined });
    const c = await s.completion;
    expect(c.ok ? undefined : c.error.details['count']).toBe(1);
  });

  it('maps a thrown AbortedError to its error', async () => {
    const s = createResultStream<number>(async (push) => {
      await push(1);
      const c = new AbortController();
      c.abort(AppError.timeout(10));
      throwIfAborted(c.signal);
      return summary(1);
    });
    expect(await collect(s)).toEqual([1]);
    const c = await s.completion;
    expect(c.ok ? undefined : c.error.code).toBe('Timeout');
    expect(c.ok ? undefined : c.error.details['count']).toBe(1);
  });

  it('propagates a producer defect to next() and completion', async () => {
    const s = createResultStream<number>(async (push) => {
      await push(1);
      throw new Error('defect');
    });
    const it = s[Symbol.asyncIterator]();
    expect(await it.next()).toEqual({ done: false, value: 1 });
    await expect(it.next()).rejects.toThrow('defect');
    await expect(s.completion).rejects.toThrow('defect');
    expect(await it.next()).toEqual({ done: true, value: undefined });
  });

  it('propagates a synchronous producer throw', async () => {
    const s = createResultStream<number>(() => {
      throw new Error('sync defect');
    });
    await expect(collect(s)).rejects.toThrow('sync defect');
    await expect(s.completion).rejects.toThrow('sync defect');
  });

  it('does not raise an unhandled rejection when completion is never awaited', async () => {
    const s = createResultStream<number>(() => Promise.reject(new Error('quiet')));
    await expect(collect(s)).rejects.toThrow('quiet');
    await flushMicrotasks();
  });
});

describe('createResultStream: cancellation', () => {
  it('cancel() mid-stream aborts the producer and completes with Cancelled', async () => {
    let producerSignal: AbortSignal | undefined;
    let finished = false;
    const s = createResultStream<number>(async (push, signal) => {
      producerSignal = signal;
      for (let i = 0; ; i++) {
        if (signal.aborted) break;
        await push(i);
      }
      finished = true;
      return summary(0);
    });
    const it = s[Symbol.asyncIterator]();
    await it.next();
    await it.next();
    s.cancel();
    s.cancel();
    expect(producerSignal?.aborted).toBe(true);
    expect(await it.next()).toEqual({ done: true, value: undefined });
    const c = await s.completion;
    expect(finished).toBe(true);
    expect(c.ok).toBe(false);
    if (c.ok) return;
    expect(c.error.code).toBe('Cancelled');
    expect(c.error.details).toEqual({ partial: true, count: 2 });
  });

  it('break in for-await cancels', async () => {
    let signalSeen: AbortSignal | undefined;
    const s = createResultStream<number>(async (push, signal) => {
      signalSeen = signal;
      for (let i = 0; i < 100 && !signal.aborted; i++) await push(i);
      return summary(100);
    });
    for await (const x of s) {
      if (x === 3) break;
    }
    expect(signalSeen?.aborted).toBe(true);
    const c = await s.completion;
    expect(c.ok ? undefined : c.error.code).toBe('Cancelled');
    expect(c.ok ? undefined : c.error.details['count']).toBe(4);
  });

  it('iterator.throw() cancels', async () => {
    const s = fromArray([1, 2, 3]);
    const it = s[Symbol.asyncIterator]();
    await it.next();
    expect(await it.throw?.(new Error('consumer'))).toEqual({ done: true, value: undefined });
    const c = await s.completion;
    expect(c.ok ? undefined : c.error.code).toBe('Cancelled');
  });

  it('cancel before start never runs the producer', async () => {
    const producer = vi.fn(async () => summary(0));
    const s = createResultStream<number>(producer);
    s.cancel();
    expect(await collect(s)).toEqual([]);
    const c = await s.completion;
    expect(c.ok ? undefined : c.error.details).toEqual({ partial: false, count: 0 });
    expect(producer).not.toHaveBeenCalled();
  });

  it('cancel after a successful completion keeps the Ok outcome', async () => {
    const s = createResultStream<number>(async (push) => {
      void push(1);
      void push(2);
      return summary(2);
    });
    const it = s[Symbol.asyncIterator]();
    expect(await it.next()).toEqual({ done: false, value: 1 });
    expect(await s.completion).toEqual(summary(2));
    s.cancel();
    expect(await it.next()).toEqual({ done: true, value: undefined });
    expect(await s.completion).toEqual(summary(2));
  });

  it('unblocks a producer waiting on push when cancelled', async () => {
    let pushResolved = false;
    const s = createResultStream<number>(async (push) => {
      void push(0);
      await push(1);
      pushResolved = true;
      await push(2); // ignored after cancel
      return summary(2);
    });
    const it = s[Symbol.asyncIterator]();
    await it.next();
    s.cancel();
    await s.completion;
    expect(pushResolved).toBe(true);
  });

  it('treats a thrown error after cancellation as the cancellation', async () => {
    const s = createResultStream<number>(async (push, signal) => {
      await push(1);
      await new Promise<void>((resolve) => {
        signal.addEventListener('abort', () => {
          resolve();
        });
      });
      throw new Error('AbortError from a library');
    });
    const it = s[Symbol.asyncIterator]();
    await it.next();
    s.cancel();
    const c = await s.completion;
    expect(c.ok ? undefined : c.error.code).toBe('Cancelled');
  });

  it('cancels from an external signal with its reason', async () => {
    const external = new AbortController();
    const s = createResultStream<number>(
      async (push, signal) => {
        for (let i = 0; !signal.aborted; i++) await push(i);
        return summary(0);
      },
      { signal: external.signal },
    );
    const it = s[Symbol.asyncIterator]();
    await it.next();
    external.abort(AppError.timeout(50));
    expect(await it.next()).toEqual({ done: true, value: undefined });
    const c = await s.completion;
    expect(c.ok ? undefined : c.error.code).toBe('Timeout');
  });

  it('is cancelled immediately when the external signal already aborted', async () => {
    const external = new AbortController();
    external.abort();
    const producer = vi.fn(async () => summary(0));
    const s = createResultStream<number>(producer, { signal: external.signal });
    expect(await collect(s)).toEqual([]);
    const c = await s.completion;
    expect(c.ok ? undefined : c.error.code).toBe('Cancelled');
    expect(producer).not.toHaveBeenCalled();
  });

  it('detaches from the external signal once complete', async () => {
    const external = new AbortController();
    const remove = vi.spyOn(external.signal, 'removeEventListener');
    const s = createResultStream<number>(async () => summary(0), { signal: external.signal });
    await collect(s);
    await s.completion;
    expect(remove).toHaveBeenCalledTimes(1);
    external.abort();
    expect(await s.completion).toEqual(summary(0));
  });
});
