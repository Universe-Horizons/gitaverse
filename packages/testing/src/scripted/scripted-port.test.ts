import { describe, expect, expectTypeOf, it } from 'vitest';

import { unsafeOid, type Oid } from '@git-averse/domain';
import { ok, type AsyncResult, type CallOptions } from '@git-averse/kernel';

import { errCode, unwrapOk } from '../__fixtures__/helpers.js';
import { FakeClock } from '../clock/fake-clock.js';

import { deepEqual, describeValue } from './deep-equal.js';
import { scriptedPort, type ScriptedPort } from './scripted-port.js';

/** A small write port, shaped like the real ones. */
interface CommitLikePort {
  commit(repo: string, message: string, o?: CallOptions): AsyncResult<Oid>;
  amend(repo: string, o?: CallOptions): AsyncResult<Oid>;
  readonly name: string;
}

const oid1 = unsafeOid('1'.repeat(40));
const oid2 = unsafeOid('2'.repeat(40));

describe('scriptedPort', () => {
  it('returns scripted values for expected calls and records them', async () => {
    const p = scriptedPort<CommitLikePort>('commit');
    p.expectCall('commit').returns(ok(oid1));
    expect(unwrapOk(await p.commit('/r', 'msg'))).toBe(oid1);
    expect(p.calls).toEqual([{ method: 'commit', args: ['/r', 'msg'], expected: true }]);
    expect(p.callsTo('commit')).toEqual([['/r', 'msg']]);
    p.verifyNoUnexpectedCalls();
    p.verifyAllExpectationsMet();
  });

  it('an unexpected call resolves Err(Internal) (no throw) and fails verification', async () => {
    const p = scriptedPort<CommitLikePort>('commit');
    const r = await p.amend('/r');
    expect(errCode(r)).toBe('Internal');
    expect(p.calls[0]?.expected).toBe(false);
    expect(() => {
      p.verifyNoUnexpectedCalls();
    }).toThrow(/commit\.amend\("\/r"\)/);
  });

  it('matches leading arguments deeply, or with a predicate', async () => {
    const p = scriptedPort<CommitLikePort>('commit');
    p.expectCall('commit', ['/r', 'second']).returns(ok(oid2));
    p.expectCall('commit', (_repo, msg) => msg.startsWith('fi')).returns(ok(oid1));
    expect(unwrapOk(await p.commit('/r', 'first'))).toBe(oid1);
    expect(unwrapOk(await p.commit('/r', 'second', { priority: 'interactive' }))).toBe(oid2);
    expect(errCode(await p.commit('/other', 'second'))).toBe('Internal');
  });

  it('expectations are consumed in declaration order; times() and persist()', async () => {
    const p = scriptedPort<CommitLikePort>('c');
    p.expectCall('commit').returns(ok(oid1));
    p.expectCall('commit').returns(ok(oid2)).times(2);
    p.expectCall('amend').returns(ok(oid1)).persist();
    const got: Oid[] = [];
    for (let i = 0; i < 3; i++) got.push(unwrapOk(await p.commit('/r', String(i))));
    expect(got).toEqual([oid1, oid2, oid2]);
    for (let i = 0; i < 5; i++) unwrapOk(await p.amend('/r'));
    expect(errCode(await p.commit('/r', 'x'))).toBe('Internal');
    p.verifyAllExpectationsMet();
  });

  it('verifyAllExpectationsMet reports unused expectations', async () => {
    const p = scriptedPort<CommitLikePort>('c');
    p.expectCall('commit').times(2);
    p.expectCall('amend').persist();
    await p.commit('/r', 'once');
    expect(() => {
      p.verifyAllExpectationsMet();
    }).toThrow(/c\.commit: used 1 of 2[\s\S]*c\.amend: used 0 of at least 1/);
  });

  it('times() rejects non-positive and fractional counts', () => {
    const p = scriptedPort<CommitLikePort>('c');
    expect(() => p.expectCall('commit').times(0)).toThrow(RangeError);
    expect(() => p.expectCall('commit').times(2.5)).toThrow(RangeError);
  });

  it('defaults to resolving undefined', async () => {
    const p = scriptedPort<{ fire(): Promise<void> }>('x');
    p.expectCall('fire');
    await expect(p.fire()).resolves.toBeUndefined();
  });

  it('throws() rejects the call (a defect)', async () => {
    const p = scriptedPort<CommitLikePort>('c');
    p.expectCall('commit').throws(new TypeError('defect'));
    await expect(p.commit('/r', 'm')).rejects.toThrow('defect');
  });

  it('delays() waits on the clock and ends with Err(Cancelled) when aborted', async () => {
    const clock = new FakeClock();
    const p = scriptedPort<CommitLikePort>('c', { clock });
    p.expectCall('commit').returns(ok(oid1)).delays(100).times(2);
    let settled = false;
    const first = p.commit('/r', 'a').then((r) => {
      settled = true;
      return r;
    });
    await clock.advance(99);
    expect(settled).toBe(false);
    await clock.advance(1);
    expect(unwrapOk(await first)).toBe(oid1);

    const ac = new AbortController();
    const second = p.commit('/r', 'b', { signal: ac.signal });
    ac.abort();
    expect(errCode(await second)).toBe('Cancelled');
    expect(clock.pendingTimers).toBe(0);
  });

  it('delays() without a clock waits in real time; a signal that never aborts is fine', async () => {
    const p = scriptedPort<CommitLikePort>('c');
    p.expectCall('commit').returns(ok(oid1)).delays(2);
    const ac = new AbortController();
    expect(unwrapOk(await p.commit('/r', 'a', { signal: ac.signal }))).toBe(oid1);
  });

  it('is not thenable, so it can be returned from async functions', async () => {
    const p = scriptedPort<CommitLikePort>('c');
    const make = async (): Promise<ScriptedPort<CommitLikePort>> => p;
    expect(await make()).toBe(p);
    expect(Reflect.get(p, 'then')).toBeUndefined();
    expect(Reflect.get(p, Symbol.iterator)).toBeUndefined();
  });

  it('method references are stable', () => {
    const p = scriptedPort<CommitLikePort>('c');
    expect(p.commit).toBe(p.commit);
  });

  it('names probed by tools (toJSON, asymmetricMatch, toString) never record calls', () => {
    const p = scriptedPort<CommitLikePort>('c');
    expect(Reflect.get(p, 'toJSON')).toBeUndefined();
    expect(Reflect.get(p, 'asymmetricMatch')).toBeUndefined();
    expect(Reflect.get(p, 'catch')).toBeUndefined();
    expect(JSON.stringify(p)).toBe('{"calls":[]}');
    expect(Object.prototype.toString.call(p)).toBe('[object Object]');
    expect(Reflect.get(p, 'constructor')).toBe(Object);
    expect(p.calls).toEqual([]);
    p.verifyNoUnexpectedCalls();
  });

  it('is typed as the port plus its controls', () => {
    const p = scriptedPort<CommitLikePort>('c');
    expectTypeOf(p.commit).toEqualTypeOf<CommitLikePort['commit']>();
    // @ts-expect-error `name` is a property, not a method: it cannot be expected.
    p.expectCall('name');
    // @ts-expect-error the matcher must accept the method's parameter types.
    p.expectCall('commit', [42]);
    expectTypeOf(p.expectCall('commit').returns)
      .parameter(0)
      .toEqualTypeOf<Awaited<ReturnType<CommitLikePort['commit']>>>();
  });
});

describe('deepEqual', () => {
  it('compares plain data structurally', () => {
    expect(deepEqual({ a: [1, { b: 'x' }] }, { a: [1, { b: 'x' }] })).toBe(true);
    expect(deepEqual({ a: 1 }, { a: 1, b: undefined })).toBe(false);
    expect(deepEqual({ a: 1 }, { b: 1 })).toBe(false);
    expect(deepEqual([1, 2], [1, 2, 3])).toBe(false);
    expect(deepEqual([1], { 0: 1 })).toBe(false);
    expect(deepEqual(Number.NaN, Number.NaN)).toBe(true);
    expect(deepEqual(0, -0)).toBe(false);
    expect(deepEqual(null, {})).toBe(false);
    expect(deepEqual(Object.create(null), {})).toBe(true);
  });

  it('compares typed arrays by type and bytes', () => {
    expect(deepEqual(new Uint8Array([1, 2]), new Uint8Array([1, 2]))).toBe(true);
    expect(deepEqual(new Uint8Array([1, 2]), new Uint8Array([1, 3]))).toBe(false);
    expect(deepEqual(new Uint8Array([1]), new Int8Array([1]))).toBe(false);
    expect(deepEqual(new Uint8Array([1]), new Uint8Array([1, 0]))).toBe(false);
    expect(deepEqual(new Uint8Array([1]), [1])).toBe(false);
  });

  it('compares Map, Set, Date and RegExp; other objects by identity', () => {
    expect(deepEqual(new Map([['a', [1]]]), new Map([['a', [1]]]))).toBe(true);
    expect(deepEqual(new Map([['a', 1]]), new Map([['b', 1]]))).toBe(false);
    expect(deepEqual(new Map([['a', 1]]), new Map())).toBe(false);
    expect(deepEqual(new Set([1, 2]), new Set([2, 1]))).toBe(true);
    expect(deepEqual(new Set([1]), new Set([2]))).toBe(false);
    expect(deepEqual(new Set([1]), [1])).toBe(false);
    expect(deepEqual(new Date(5), new Date(5))).toBe(true);
    expect(deepEqual(new Date(5), 5)).toBe(false);
    expect(deepEqual(/a/g, /a/g)).toBe(true);
    expect(deepEqual(/a/g, /a/)).toBe(false);
    class K {
      readonly x = 1;
    }
    expect(deepEqual(new K(), new K())).toBe(false);
  });

  it('describeValue renders compactly', () => {
    expect(describeValue('a"b')).toBe('"a\\"b"');
    expect(describeValue(10n)).toBe('10n');
    expect(describeValue(() => 1)).toBe('<function>');
    expect(describeValue(new Uint8Array(3))).toBe('Uint8Array(3)');
    expect(describeValue({ a: 1 })).toBe('{"a":1}');
    expect(describeValue(undefined)).toBe('undefined');
    expect(describeValue({ s: 'x'.repeat(200) })).toMatch(/\.\.\.$/);
    const cyclic: Record<string, unknown> = {};
    cyclic['c'] = cyclic;
    expect(describeValue(cyclic)).toBe('<object>');
  });
});
