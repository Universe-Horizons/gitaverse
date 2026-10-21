import { describe, expect, it } from 'vitest';

import { OutputBuffer } from './buffer.js';

describe('OutputBuffer', () => {
  it('keeps everything under the cap', () => {
    const b = new OutputBuffer(10);
    b.append('abc');
    b.append('def');
    expect(b.snapshot()).toBe('abcdef');
    expect(b.size).toBe(6);
    expect(b.total).toBe(6);
    expect(b.truncated).toBe(false);
  });

  it('drops the oldest output over the cap and remembers the total', () => {
    const b = new OutputBuffer(5);
    b.append('abc');
    b.append('defgh');
    expect(b.snapshot()).toBe('defgh');
    expect(b.total).toBe(8);
    expect(b.truncated).toBe(true);
  });

  it('trims inside a single chunk', () => {
    const b = new OutputBuffer(3);
    b.append('abcdefgh');
    expect(b.snapshot()).toBe('fgh');
  });

  it('never starts in the middle of a surrogate pair', () => {
    const b = new OutputBuffer(2);
    b.append('a😀b'); // a, high, low, b: dropping 2 units would leave the low surrogate first
    expect(b.snapshot()).toBe('b');
    const c = new OutputBuffer(3);
    c.append('a😀b');
    expect(c.snapshot()).toBe('😀b');
  });

  it('ignores empty chunks and handles a zero cap', () => {
    const b = new OutputBuffer(0);
    b.append('');
    b.append('xyz');
    expect(b.snapshot()).toBe('');
    expect(b.total).toBe(3);
  });

  it('a snapshot does not disturb later appends', () => {
    const b = new OutputBuffer(100);
    b.append('a');
    b.append('b');
    expect(b.snapshot()).toBe('ab');
    b.append('c');
    expect(b.snapshot()).toBe('abc');
  });

  it('keeps many tiny chunks bounded and in order (no quadratic trimming)', () => {
    const b = new OutputBuffer(1000);
    const n = 200_000;
    for (let i = 0; i < n; i++) b.append(String.fromCharCode(97 + (i % 26)));
    expect(b.size).toBe(1000);
    expect(b.total).toBe(n);
    let want = '';
    for (let i = n - 1000; i < n; i++) want += String.fromCharCode(97 + (i % 26));
    expect(b.snapshot()).toBe(want);
    b.append('Z');
    expect(b.snapshot()).toBe(want.slice(1) + 'Z');
  });
});
