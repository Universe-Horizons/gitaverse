import { describe, expect, it } from 'vitest';

import { TextQueue, TextTail, concatBytes } from './text-queue.js';

async function drain(q: AsyncIterable<string>): Promise<string[]> {
  const out: string[] = [];
  for await (const x of q) out.push(x);
  return out;
}

describe('TextQueue', () => {
  it('hands chunks to a waiting consumer and buffers otherwise', async () => {
    const q = new TextQueue(100);
    const it = q[Symbol.asyncIterator]();
    const first = it.next();
    q.push('a');
    expect(await first).toEqual({ done: false, value: 'a' });
    q.push('b');
    q.push('');
    q.push('c');
    q.end();
    q.push('ignored');
    expect(await drain({ [Symbol.asyncIterator]: () => it })).toEqual(['b', 'c']);
  });

  it('drops the oldest chunks when the consumer lags', async () => {
    const q = new TextQueue(5);
    for (const s of ['aaa', 'bbb', 'ccc']) q.push(s);
    q.end();
    expect(q.dropped).toBe(2);
    expect(await drain(q)).toEqual(['ccc']);
  });

  it('end() releases waiting consumers and return() discards the backlog', async () => {
    const q = new TextQueue(100);
    const it = q[Symbol.asyncIterator]();
    const pending = it.next();
    q.end();
    q.end();
    expect(await pending).toEqual({ done: true, value: undefined });
    const q2 = new TextQueue(100);
    q2.push('x');
    const it2 = q2[Symbol.asyncIterator]();
    await it2.return?.();
    expect(await it2.next()).toEqual({ done: true, value: undefined });
  });
});

describe('TextTail', () => {
  it('keeps the last max code units without splitting surrogate pairs', () => {
    const t = new TextTail(4);
    t.append('ab');
    expect(t.text).toBe('ab');
    expect(t.truncated).toBe(false);
    t.append('cdef');
    expect(t.text).toBe('cdef');
    expect(t.truncated).toBe(true);
    const u = new TextTail(3);
    u.append('a😀bc');
    expect(u.text).toBe('bc');
    const big = new TextTail(2);
    for (let i = 0; i < 10; i++) big.append('xyz');
    expect(big.text).toBe('yz');
  });
});

describe('concatBytes', () => {
  it('concatenates and truncates to total', () => {
    const a = new Uint8Array([1, 2]);
    const b = new Uint8Array([3, 4, 5]);
    expect([...concatBytes([a, b])]).toEqual([1, 2, 3, 4, 5]);
    expect([...concatBytes([a, b], 3)]).toEqual([1, 2, 3]);
    expect([...concatBytes([a, b], 2)]).toEqual([1, 2]);
    expect(concatBytes([]).length).toBe(0);
  });
});
