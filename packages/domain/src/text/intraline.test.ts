import { describe, expect, it } from 'vitest';

import type { DiffLine } from '../model/index.js';

import { intralineDiff } from './index.js';

const ctx = (text: string): DiffLine => ({ kind: 'context', text });
const add = (text: string): DiffLine => ({ kind: 'add', text });
const del = (text: string): DiffLine => ({ kind: 'del', text });

describe('intralineDiff', () => {
  it('returns nothing without changes', () => {
    expect(intralineDiff([])).toEqual([]);
    expect(intralineDiff([ctx('a'), ctx('b')])).toEqual([]);
  });
  it('pairs a single del with the following add', () => {
    const pairs = intralineDiff([ctx('x'), del('let a = 1;'), add('let a = 2;'), ctx('y')]);
    expect(pairs).toHaveLength(1);
    expect(pairs[0]).toMatchObject({ delIndex: 1, addIndex: 2 });
    expect(pairs[0]?.segments).toEqual([
      { kind: 'equal', text: 'let a = ' },
      { kind: 'del', text: '1' },
      { kind: 'add', text: '2' },
      { kind: 'equal', text: ';' },
    ]);
  });
  it('pairs the i-th del with the i-th add and leaves surplus lines unpaired', () => {
    const lines = [del('one'), del('two'), del('three'), add('uno'), add('dos')];
    expect(intralineDiff(lines).map((p) => [p.delIndex, p.addIndex])).toEqual([
      [0, 3],
      [1, 4],
    ]);
    const more = [del('one'), add('uno'), add('dos')];
    expect(intralineDiff(more).map((p) => [p.delIndex, p.addIndex])).toEqual([[0, 1]]);
  });
  it('does not pair adds that precede dels, pure adds, pure dels, or runs split by context', () => {
    expect(intralineDiff([add('a'), del('b')])).toEqual([]);
    expect(intralineDiff([add('a'), add('b')])).toEqual([]);
    expect(intralineDiff([del('a'), del('b')])).toEqual([]);
    expect(intralineDiff([del('a'), ctx('c'), add('b')])).toEqual([]);
  });
  it('handles multiple blocks independently', () => {
    const lines = [del('a1'), add('a2'), ctx('m'), del('b1'), add('b2')];
    expect(intralineDiff(lines).map((p) => [p.delIndex, p.addIndex])).toEqual([
      [0, 1],
      [3, 4],
    ]);
  });
  it('reports similarity between 0 and 1', () => {
    const [same, different, empty] = intralineDiff([
      del('abc def'),
      add('abc deg'),
      ctx('-'),
      del('aaaa'),
      add('zzzz'),
      ctx('-'),
      del(''),
      add(''),
    ]);
    expect(same?.similarity).toBeGreaterThan(0.5);
    expect(different?.similarity).toBe(0);
    expect(empty?.similarity).toBe(1);
  });
  it('accepts full DiffLine records with line numbers and the no-newline marker', () => {
    const line: DiffLine = { kind: 'del', text: 'a', oldNo: 1, noNewline: true };
    expect(intralineDiff([line, { kind: 'add', text: 'b', newNo: 1 }])).toHaveLength(1);
  });
});
