import { describe, expect, it } from 'vitest';

import { AbortedError, AppError } from './errors.js';
import { Result, err, ok, type AsyncResult } from './result.js';

const boom = AppError.create({ code: 'Io', message: { key: 'k', fallback: 'f' } });

describe('ok / err', () => {
  it('build the two branches', () => {
    expect(ok(1)).toEqual({ ok: true, value: 1 });
    expect(err('e')).toEqual({ ok: false, error: 'e' });
    expect(ok(undefined)).toEqual({ ok: true, value: undefined });
  });

  it('narrow on .ok', () => {
    const r: Result<number, string> = Math.abs(-1) > 0 ? ok(2) : err('no');
    if (r.ok) expect(r.value).toBe(2);
    else expect.unreachable();
  });
});

describe('Result combinators', () => {
  it('map transforms only successes', () => {
    expect(Result.map(ok(2), (n) => n * 3)).toEqual(ok(6));
    const e = err('x');
    expect(Result.map(e, () => 1)).toBe(e);
  });

  it('mapErr transforms only failures', () => {
    expect(Result.mapErr(err(2), (n) => `e${String(n)}`)).toEqual(err('e2'));
    const o = ok(1);
    expect(Result.mapErr(o, () => 'never')).toBe(o);
  });

  it('andThen chains and short-circuits', () => {
    const half = (n: number): Result<number, string> => (n % 2 === 0 ? ok(n / 2) : err('odd'));
    expect(Result.andThen(ok(8), half)).toEqual(ok(4));
    expect(Result.andThen(ok(3), half)).toEqual(err('odd'));
    let called = false;
    const first = err('first');
    expect(
      Result.andThen(first, () => {
        called = true;
        return ok(1);
      }),
    ).toBe(first);
    expect(called).toBe(false);
  });

  it('all collects values in order or returns the first failure', () => {
    expect(Result.all([ok(1), ok('a'), ok(true)])).toEqual(ok([1, 'a', true]));
    expect(Result.all([])).toEqual(ok([]));
    const e1 = err('e1');
    expect(Result.all([ok(1), e1, err('e2')])).toBe(e1);
  });

  it('unwrapOr returns the value or the fallback', () => {
    expect(Result.unwrapOr(ok(1), 0)).toBe(1);
    expect(Result.unwrapOr(err('x'), 0)).toBe(0);
  });

  it('isOk / isErr are type guards', () => {
    const r: Result<number, string> = ok(1);
    expect(Result.isOk(r)).toBe(true);
    expect(Result.isErr(r)).toBe(false);
    expect(Result.isErr(err(''))).toBe(true);
    expect(Result.isOk(err(''))).toBe(false);
  });
});

describe('Result.fromThrowable', () => {
  it('wraps a returned value', () => {
    expect(Result.fromThrowable(() => JSON.parse('{"a":1}') as unknown)).toEqual(ok({ a: 1 }));
  });

  it('maps an arbitrary exception to Internal with the cause', () => {
    const r = Result.fromThrowable(() => JSON.parse('{') as unknown);
    expect(r.ok).toBe(false);
    if (r.ok) return;
    expect(r.error.code).toBe('Internal');
    expect(r.error.cause).toBeInstanceOf(Error);
  });

  it('keeps a thrown AppError and unwraps AbortedError', () => {
    const thrownAppError = Result.fromThrowable(() => {
      // An AppError object is thrown on purpose to check identity is kept.
      throw boom as unknown as Error;
    });
    expect(thrownAppError).toEqual(err(boom));
    const cancelled = AppError.cancelled();
    expect(
      Result.fromThrowable(() => {
        throw new AbortedError(cancelled);
      }),
    ).toEqual(err(cancelled));
  });

  it('uses a custom mapper', () => {
    const r = Result.fromThrowable(
      () => {
        throw new Error('ENOENT');
      },
      () => AppError.create({ code: 'NotFound', message: { key: 'nf', fallback: 'nf' } }),
    );
    expect(r.ok ? undefined : r.error.code).toBe('NotFound');
  });
});

describe('Result.fromPromise', () => {
  it('resolves to Ok and maps rejections', async () => {
    expect(await Result.fromPromise(Promise.resolve(5))).toEqual(ok(5));
    const r = await Result.fromPromise(Promise.reject(new Error('x')));
    expect(r.ok ? undefined : r.error.code).toBe('Internal');
    const custom: AsyncResult<never> = Result.fromPromise(
      Promise.reject(new Error('y')),
      () => boom,
    );
    expect(await custom).toEqual(err(boom));
  });
});
