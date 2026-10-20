import { describe, expect, it, vi } from 'vitest';

import { deferred, type Deferred } from './deferred.js';
import { AppError } from './errors.js';
import { err, ok, type Result } from './result.js';
import { onAbort } from './signals.js';
import { singleFlight } from './single-flight.js';

interface Call {
  readonly arg: string;
  readonly signal: AbortSignal;
  readonly result: Deferred<Result<string>>;
}

function harness() {
  const calls: Call[] = [];
  const fn = vi.fn((arg: string, signal: AbortSignal) => {
    const result = deferred<Result<string>>();
    calls.push({ arg, signal, result });
    return result.promise;
  });
  const flight = singleFlight(fn, (arg: string) => arg);
  return { calls, fn, flight };
}

describe('singleFlight', () => {
  it('dedupes concurrent calls with the same key', async () => {
    const { calls, fn, flight } = harness();
    const a = flight('status');
    const b = flight('status');
    const c = flight('other');
    expect(fn).toHaveBeenCalledTimes(2);
    calls[0]?.result.resolve(ok('S'));
    calls[1]?.result.resolve(ok('O'));
    expect(await a).toEqual(ok('S'));
    expect(await b).toEqual(ok('S'));
    expect(await c).toEqual(ok('O'));
  });

  it('does not cache after settling', async () => {
    const { calls, fn, flight } = harness();
    const a = flight('k');
    calls[0]?.result.resolve(ok('1'));
    await a;
    const b = flight('k');
    expect(fn).toHaveBeenCalledTimes(2);
    calls[1]?.result.resolve(ok('2'));
    expect(await b).toEqual(ok('2'));
  });

  it('shares Err results too', async () => {
    const { calls, flight } = harness();
    const a = flight('k');
    const b = flight('k');
    const failure = AppError.create({ code: 'IndexLocked', message: { key: 'l', fallback: 'l' } });
    calls[0]?.result.resolve(err(failure));
    expect(await a).toEqual(err(failure));
    expect(await b).toEqual(err(failure));
  });

  it('an aborting subscriber gets Cancelled; the call continues for the others', async () => {
    const { calls, flight } = harness();
    const c1 = new AbortController();
    const c2 = new AbortController();
    const a = flight('k', { signal: c1.signal });
    const b = flight('k', { signal: c2.signal });
    c1.abort();
    const ra = await a;
    expect(ra.ok ? undefined : ra.error.code).toBe('Cancelled');
    expect(calls[0]?.signal.aborted).toBe(false);
    calls[0]?.result.resolve(ok('done'));
    expect(await b).toEqual(ok('done'));
  });

  it('aborts the underlying call only when every subscriber aborted', async () => {
    const { calls, fn, flight } = harness();
    const controllers = [new AbortController(), new AbortController(), new AbortController()];
    const results = controllers.map((c) => flight('k', { signal: c.signal }));
    controllers[0]?.abort();
    controllers[1]?.abort();
    expect(calls[0]?.signal.aborted).toBe(false);
    controllers[2]?.abort(AppError.timeout(10));
    expect(calls[0]?.signal.aborted).toBe(true);
    const codes = (await Promise.all(results)).map((r) => (r.ok ? 'ok' : r.error.code));
    expect(codes).toEqual(['Cancelled', 'Cancelled', 'Timeout']);
    // The aborted flight is forgotten: the next caller starts a fresh call.
    void flight('k');
    expect(fn).toHaveBeenCalledTimes(2);
    expect(calls[1]?.signal.aborted).toBe(false);
  });

  it('a subscriber without a signal keeps the flight alive', async () => {
    const { calls, flight } = harness();
    const c = new AbortController();
    const withSignal = flight('k', { signal: c.signal });
    const without = flight('k');
    c.abort();
    expect(calls[0]?.signal.aborted).toBe(false);
    calls[0]?.result.resolve(ok('v'));
    expect((await withSignal).ok).toBe(false);
    expect(await without).toEqual(ok('v'));
  });

  it('returns Cancelled immediately for an already-aborted signal without calling fn', async () => {
    const { fn, flight } = harness();
    const c = new AbortController();
    c.abort();
    const r = await flight('k', { signal: c.signal });
    expect(r.ok ? undefined : r.error.code).toBe('Cancelled');
    expect(fn).not.toHaveBeenCalled();
  });

  it('a late joiner after partial aborts still shares the running call', async () => {
    const { calls, fn, flight } = harness();
    const c1 = new AbortController();
    const c2 = new AbortController();
    const a = flight('k', { signal: c1.signal });
    flight('k', { signal: c2.signal }).catch(() => undefined);
    c1.abort();
    const late = flight('k');
    expect(fn).toHaveBeenCalledTimes(1);
    c2.abort();
    expect(calls[0]?.signal.aborted).toBe(false); // `late` has no signal
    calls[0]?.result.resolve(ok('x'));
    expect(await late).toEqual(ok('x'));
    expect((await a).ok).toBe(false);
  });

  it('releases abort listeners after the call settles', async () => {
    const { calls, flight } = harness();
    const c = new AbortController();
    const remove = vi.spyOn(c.signal, 'removeEventListener');
    const a = flight('k', { signal: c.signal });
    calls[0]?.result.resolve(ok('v'));
    await a;
    expect(remove).toHaveBeenCalledTimes(1);
    c.abort();
    expect(await a).toEqual(ok('v'));
  });

  it('propagates a rejection (defect) to waiting callers only', async () => {
    const { calls, flight } = harness();
    const c = new AbortController();
    const aborted = flight('k', { signal: c.signal });
    const waiting = flight('k', { signal: new AbortController().signal });
    const plain = flight('k');
    c.abort();
    calls[0]?.result.reject(new Error('defect'));
    expect((await aborted).ok).toBe(false);
    await expect(waiting).rejects.toThrow('defect');
    await expect(plain).rejects.toThrow('defect');
  });

  it('a defect with no remaining caller does not cause an unhandled rejection', async () => {
    const { calls, flight } = harness();
    const c = new AbortController();
    const a = flight('k', { signal: c.signal });
    c.abort();
    await a;
    calls[0]?.result.reject(new Error('nobody listens'));
    await Promise.resolve();
  });

  it('converts a synchronous throw of fn into a rejection', async () => {
    const flight = singleFlight(
      (): Promise<Result<number>> => {
        throw new Error('sync');
      },
      (n) => String(n),
    );
    await expect(flight(1)).rejects.toThrow('sync');
    await expect(flight(1)).rejects.toThrow('sync');
  });

  it('passes the argument and an abortable signal to fn', async () => {
    let seen: AbortSignal | undefined;
    const flight = singleFlight(
      (arg: { repo: string; untracked: boolean }, signal: AbortSignal) => {
        seen = signal;
        return new Promise<Result<string>>((resolve) => {
          onAbort(signal, () => {
            resolve(err(AppError.cancelled()));
          });
          if (!arg.untracked) resolve(ok(arg.repo));
        });
      },
      (arg) => `${arg.repo}:${String(arg.untracked)}`,
    );
    expect(await flight({ repo: 'r', untracked: false })).toEqual(ok('r'));
    const c = new AbortController();
    const p = flight({ repo: 'r', untracked: true }, { signal: c.signal });
    c.abort();
    expect((await p).ok).toBe(false);
    expect(seen?.aborted).toBe(true);
  });
});

describe('singleFlight bookkeeping', () => {
  it('a superseded flight settling late does not evict the newer flight', async () => {
    const { calls, fn, flight } = harness();
    const c = new AbortController();
    const first = flight('k', { signal: c.signal });
    c.abort(); // flight 1 is abandoned and forgotten
    await first;
    const second = flight('k');
    expect(fn).toHaveBeenCalledTimes(2);
    calls[0]?.result.resolve(ok('stale'));
    await Promise.resolve();
    await Promise.resolve();
    const third = flight('k');
    expect(fn).toHaveBeenCalledTimes(2); // still joins flight 2
    calls[1]?.result.resolve(ok('fresh'));
    expect(await second).toEqual(ok('fresh'));
    expect(await third).toEqual(ok('fresh'));
  });
});
