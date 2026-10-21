import { describe, expect, it } from 'vitest';

import { AppError, deferred, err, ok, type Result } from '@git-averse/kernel';

import type { ProgressEvent, ProgressUpdate } from '../types.js';

import { maxBufferedEvents, startOperation, type OperationControl } from './operation.js';

function meterEvent(phase: ProgressUpdate['phase'], current: number): ProgressUpdate {
  return {
    kind: 'progress',
    source: 'local',
    phase,
    title: phase,
    current,
    total: 100,
    percent: current,
    bytes: null,
    bytesPerSecond: null,
    done: false,
  };
}

const msg = (text: string): ProgressEvent => ({ kind: 'message', source: 'local', text });

/** An operation whose runner the test finishes by hand. */
function manual(external?: AbortSignal) {
  const finish = deferred<Result<string>>();
  let control: OperationControl | undefined;
  const op = startOperation(async (c) => {
    control = c;
    return finish.promise;
  }, external);
  const ctl = (): OperationControl => {
    if (control === undefined) throw new Error('not started');
    return control;
  };
  return { op, finish, ctl };
}

describe('startOperation', () => {
  it('starts eagerly and settles result and completion without being iterated', async () => {
    let started = false;
    const op = startOperation(async () => {
      started = true;
      return ok(42);
    });
    expect(started).toBe(true);
    expect(await op.result).toEqual({ ok: true, value: 42 });
    expect(await op.completion).toEqual({ ok: true, value: { count: 0, partial: false } });
  });

  it('delivers events in order and ends after the result', async () => {
    const { op, finish, ctl } = manual();
    ctl().emit(msg('a'));
    const it1 = op[Symbol.asyncIterator]();
    expect(await it1.next()).toEqual({ done: false, value: msg('a') });
    const pending = it1.next();
    ctl().emit(msg('b'));
    expect(await pending).toEqual({ done: false, value: msg('b') });
    const waiting = it1.next();
    finish.resolve(ok('done'));
    expect(await waiting).toEqual({ done: true, value: undefined });
    expect(await op.completion).toEqual({ ok: true, value: { count: 2, partial: false } });
  });

  it('keeps queued events readable after the result settled', async () => {
    const { op, finish, ctl } = manual();
    ctl().emit(msg('a'));
    ctl().emit(msg('b'));
    finish.resolve(ok('x'));
    await op.result;
    const got: ProgressEvent[] = [];
    for await (const e of op) got.push(e);
    expect(got).toEqual([msg('a'), msg('b')]);
    ctl().emit(msg('late'));
    expect(await op[Symbol.asyncIterator]().next()).toEqual({ done: true, value: undefined });
  });

  it('bounds the buffer by dropping the oldest meter updates first', async () => {
    const { op, finish, ctl } = manual();
    ctl().emit(msg('first'));
    for (let i = 0; i < maxBufferedEvents * 3; i++) ctl().emit(meterEvent('receiving', i));
    ctl().emit(msg('last'));
    finish.resolve(ok('x'));
    const got: ProgressEvent[] = [];
    for await (const e of op) got.push(e);
    expect(got.length).toBe(maxBufferedEvents);
    expect(got[0]).toEqual(msg('first'));
    expect(got[got.length - 1]).toEqual(msg('last'));
    const last = got[got.length - 2];
    expect(last?.kind === 'progress' && last.current).toBe(maxBufferedEvents * 3 - 1);
  });

  it('drops the oldest message when only messages are buffered', async () => {
    const { op, finish, ctl } = manual();
    for (let i = 0; i <= maxBufferedEvents; i++) ctl().emit(msg(String(i)));
    finish.resolve(ok('x'));
    const got: ProgressEvent[] = [];
    for await (const e of op) got.push(e);
    expect(got.length).toBe(maxBufferedEvents);
    expect(got[0]).toEqual(msg('1'));
  });

  it('cancel() aborts the runner, ends iteration and completes with Cancelled', async () => {
    const { op, finish, ctl } = manual();
    const it1 = op[Symbol.asyncIterator]();
    const waiting = it1.next();
    op.cancel();
    op.cancel();
    expect(ctl().signal.aborted).toBe(true);
    expect(await waiting).toEqual({ done: true, value: undefined });
    finish.resolve(err(AppError.cancelled()));
    expect((await op.result).ok).toBe(false);
    const c = await op.completion;
    expect(!c.ok && c.error.code).toBe('Cancelled');
  });

  it('completion is Cancelled after cancel() even when the runner then succeeded', async () => {
    const { op, finish } = manual();
    op.cancel();
    finish.resolve(ok('raced'));
    expect(await op.result).toEqual({ ok: true, value: 'raced' });
    const c = await op.completion;
    expect(!c.ok && c.error.code).toBe('Cancelled');
  });

  it('breaking out of the loop cancels the operation', async () => {
    const { op, finish, ctl } = manual();
    ctl().emit(msg('a'));
    for await (const e of op) {
      expect(e).toEqual(msg('a'));
      break;
    }
    expect(ctl().signal.aborted).toBe(true);
    finish.resolve(err(AppError.cancelled()));
    await op.result;
  });

  it('return() after the end does not cancel', async () => {
    const { op, finish, ctl } = manual();
    finish.resolve(ok('x'));
    await op.result;
    const it1 = op[Symbol.asyncIterator]();
    expect(await it1.return?.()).toEqual({ done: true, value: undefined });
    expect(ctl().signal.aborted).toBe(false);
  });

  it('an external signal cancels with its reason (Timeout stays Timeout)', async () => {
    const controller = new AbortController();
    const { op, finish, ctl } = manual(controller.signal);
    controller.abort(AppError.timeout(5));
    expect(ctl().signal.aborted).toBe(true);
    finish.resolve(err(AppError.timeout(5)));
    const c = await op.completion;
    expect(!c.ok && c.error.code).toBe('Timeout');
  });

  it('an external plain abort becomes Cancelled; a pre-aborted signal cancels at once', async () => {
    const controller = new AbortController();
    controller.abort();
    const { op, finish, ctl } = manual(controller.signal);
    expect(ctl().signal.aborted).toBe(true);
    finish.resolve(err(AppError.cancelled()));
    const c = await op.completion;
    expect(!c.ok && c.error.code).toBe('Cancelled');
  });

  it('forwards an Err result to completion', async () => {
    const op = startOperation(async () =>
      err(AppError.create({ code: 'AuthFailed', message: { key: 'k', fallback: 'f' } })),
    );
    const c = await op.completion;
    expect(!c.ok && c.error.code).toBe('AuthFailed');
  });

  it('a second iterator sees the end', async () => {
    const { op, finish, ctl } = manual();
    ctl().emit(msg('a'));
    const first = op[Symbol.asyncIterator]();
    const second = op[Symbol.asyncIterator]();
    expect(await second.next()).toEqual({ done: true, value: undefined });
    expect(await second.return?.()).toEqual({ done: true, value: undefined });
    expect(await first.next()).toEqual({ done: false, value: msg('a') });
    finish.resolve(ok('x'));
  });

  it('a defect in the runner rejects result and completion and wakes the consumer', async () => {
    const boom = new Error('defect');
    const gate = deferred<undefined>();
    const op = startOperation(async () => {
      await gate.promise;
      throw boom;
    });
    const waiting = op[Symbol.asyncIterator]().next();
    gate.resolve(undefined);
    await expect(op.result).rejects.toBe(boom);
    await expect(op.completion).rejects.toBe(boom);
    expect(await waiting).toEqual({ done: true, value: undefined });
  });
});
