import { describe, expect, it } from 'vitest';

import {
  AppError,
  createResultStream,
  deferred,
  err,
  ok,
  type Result,
  type StreamSummary,
} from '@git-averse/kernel';
import { FakeClock } from '@git-averse/testing';

import { abortedResult, callScope, mapLimit, scoped, stableKey, tokenOf } from './call.js';
import { decodeCursor, encodeCursor, pageSize, parseCount } from './cursor.js';
import { oidRevspec } from './revs.js';
import { collect } from './stream.js';

describe('callScope / scoped', () => {
  it('passes options through without a clock (timeoutMs to every child call)', () => {
    const c = new AbortController();
    const scope = callScope(
      { signal: c.signal, timeoutMs: 5, correlationId: 'x' },
      undefined,
      'visible',
    );
    expect(scope.options).toEqual({
      signal: c.signal,
      priority: 'visible',
      timeoutMs: 5,
      correlationId: 'x',
    });
    expect(callScope(undefined, undefined, 'background').options).toEqual({
      priority: 'background',
    });
    scope.release();
  });

  it('turns timeoutMs into one deadline with a clock', async () => {
    const clock = new FakeClock();
    const c = new AbortController();
    const scope = callScope(
      { signal: c.signal, timeoutMs: 100, priority: 'interactive' },
      clock,
      'visible',
    );
    expect(scope.options.timeoutMs).toBeUndefined();
    expect(scope.options.priority).toBe('interactive');
    expect(scope.signal?.aborted).toBe(false);
    await clock.advance(100);
    expect(scope.signal?.aborted).toBe(true);
    expect(abortedResult(scope.signal)).toMatchObject({ ok: false, error: { code: 'Timeout' } });
    scope.release();
    scope.release();
    // The caller's own abort also aborts the scope.
    const c2 = new AbortController();
    const s2 = callScope({ signal: c2.signal, timeoutMs: 100 }, clock, 'visible');
    c2.abort();
    expect(abortedResult(s2.signal)).toMatchObject({ ok: false, error: { code: 'Cancelled' } });
    s2.release();
    expect(abortedResult(undefined)).toBeUndefined();
  });

  it('scoped short-circuits an aborted call and releases on throw', async () => {
    const c = new AbortController();
    c.abort();
    let ran = false;
    expect(
      await scoped({ signal: c.signal }, undefined, 'visible', () => {
        ran = true;
        return Promise.resolve(ok(1));
      }),
    ).toMatchObject({ ok: false, error: { code: 'Cancelled' } });
    expect(ran).toBe(false);
    await expect(
      scoped({ timeoutMs: 10 }, new FakeClock(), 'visible', () =>
        Promise.reject(new Error('defect')),
      ),
    ).rejects.toThrow('defect');
  });
});

describe('mapLimit', () => {
  it('keeps order and the concurrency bound', async () => {
    let active = 0;
    let peak = 0;
    const r = await mapLimit([1, 2, 3, 4, 5, 6, 7], 3, async (x) => {
      active++;
      peak = Math.max(peak, active);
      await Promise.resolve();
      active--;
      return ok(x * 10);
    });
    expect(r).toEqual(ok([10, 20, 30, 40, 50, 60, 70]));
    expect(peak).toBe(3);
    expect(await mapLimit([], 4, () => Promise.resolve(ok(1)))).toEqual(ok([]));
  });

  it('stops starting work after the first failure', async () => {
    const started: number[] = [];
    const failure = AppError.create({ code: 'GitFailed', message: { key: 'k', fallback: 'x' } });
    const r = await mapLimit([1, 2, 3, 4, 5], 1, (x) => {
      started.push(x);
      return Promise.resolve(x === 2 ? err(failure) : ok(x));
    });
    expect(r).toEqual(err(failure));
    expect(started).toEqual([1, 2]);
  });
});

describe('tokenOf / stableKey', () => {
  it('gives each object a distinct, stable token', () => {
    const a = {};
    const b = {};
    expect(tokenOf(a)).toBe(tokenOf(a));
    expect(tokenOf(a)).not.toBe(tokenOf(b));
  });

  it('is independent of key order and undefined fields', () => {
    expect(stableKey({ b: 1, a: 'x', c: undefined })).toBe(stableKey({ a: 'x', b: 1 }));
    expect(stableKey({ a: 1 })).not.toBe(stableKey({ a: 2 }));
  });
});

describe('cursors', () => {
  it('round-trip and reject anything malformed', () => {
    const c = encodeCursor('t1', ['abc', 12]);
    expect(decodeCursor(c, 't1', 2)).toEqual(ok(['abc', '12']));
    for (const bad of [
      '',
      't1',
      't1.abc',
      't2.abc.12',
      't1.a b.12',
      't1.abc.12.3',
      `t1.${'a'.repeat(5000)}.1`,
    ]) {
      expect(decodeCursor(bad, 't1', 2)).toMatchObject({
        ok: false,
        error: { code: 'InvalidArgument' },
      });
    }
  });

  it('parseCount accepts canonical non-negative integers only', () => {
    expect(parseCount('0')).toBe(0);
    expect(parseCount('42')).toBe(42);
    for (const bad of ['', '-1', '01', '1.5', '1e3', ' 1', '9999999999999999'])
      expect(parseCount(bad)).toBeUndefined();
  });

  it('pageSize validates the range', () => {
    expect(pageSize(undefined, 10, 20)).toEqual(ok(10));
    expect(pageSize(20, 10, 20)).toEqual(ok(20));
    expect(pageSize(21, 10, 20).ok).toBe(false);
    expect(pageSize(0, 10, 20).ok).toBe(false);
  });

  it('oidRevspec accepts full sha1 and sha256 ids only', () => {
    expect(oidRevspec('a'.repeat(40)).ok).toBe(true);
    expect(oidRevspec('b'.repeat(64)).ok).toBe(true);
    for (const bad of ['a'.repeat(39), 'A'.repeat(40), 'HEAD', 'a'.repeat(50)]) {
      expect(oidRevspec(bad)).toMatchObject({ ok: false, error: { code: 'InvalidArgument' } });
    }
  });
});

describe('collect', () => {
  const numbers = (n: number, end: Result<StreamSummary> = ok({ count: n, partial: false })) =>
    createResultStream<number>(async (push) => {
      for (let i = 0; i < n; i++) await push(i);
      return end;
    });

  it('takes a prefix and cancels the rest; reads short streams to their end', async () => {
    expect(await collect(numbers(10), 3)).toEqual(ok([0, 1, 2]));
    expect(await collect(numbers(2), 3)).toEqual(ok([0, 1]));
    expect(await collect(numbers(5), 0)).toEqual(ok([]));
  });

  it('returns the stream failure and the caller’s abort', async () => {
    const failure = AppError.create({ code: 'ParseError', message: { key: 'k', fallback: 'x' } });
    expect(await collect(numbers(2, err(failure)), 5)).toMatchObject({
      ok: false,
      error: { code: 'ParseError', details: { partial: true, count: 2 } },
    });
    const c = new AbortController();
    const gate = deferred<undefined>();
    const stream = createResultStream<number>(async (push) => {
      await push(1);
      await gate.promise;
      return ok({ count: 1, partial: false });
    });
    const p = collect(stream, 5, c.signal);
    c.abort();
    gate.resolve(undefined);
    expect(await p).toMatchObject({ ok: false, error: { code: 'Cancelled' } });
  });
});
