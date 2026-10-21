import { describe, expect, it } from 'vitest';

import { wordDiff, type WordDiffSegment } from './index.js';

const eq = (text: string): WordDiffSegment => ({ kind: 'equal', text });
const add = (text: string): WordDiffSegment => ({ kind: 'add', text });
const del = (text: string): WordDiffSegment => ({ kind: 'del', text });

describe('wordDiff', () => {
  it('returns nothing for two empty strings and one equal segment for identical text', () => {
    expect(wordDiff('', '')).toEqual([]);
    expect(wordDiff('same text', 'same text')).toEqual([eq('same text')]);
  });
  it('replaces one word', () => {
    expect(wordDiff('the quick fox', 'the slow fox')).toEqual([
      eq('the '),
      del('quick'),
      add('slow'),
      eq(' fox'),
    ]);
  });
  it('handles pure insertion and pure deletion', () => {
    expect(wordDiff('a c', 'a b c')).toEqual([eq('a '), add('b '), eq('c')]);
    expect(wordDiff('a b c', 'a c')).toEqual([eq('a '), del('b '), eq('c')]);
    expect(wordDiff('', 'new')).toEqual([add('new')]);
    expect(wordDiff('old', '')).toEqual([del('old')]);
  });
  it('treats punctuation as separate tokens', () => {
    expect(wordDiff('foo(bar)', 'foo(baz)')).toEqual([eq('foo('), del('bar'), add('baz'), eq(')')]);
  });
  it('treats identifiers with underscores and digits as one word', () => {
    expect(wordDiff('my_var1 = 2', 'my_var2 = 2')).toEqual([
      del('my_var1'),
      add('my_var2'),
      eq(' = 2'),
    ]);
  });
  it('keeps combining marks and non-Latin letters inside words', () => {
    expect(wordDiff('héllo wörld', 'héllo wörlds')).toEqual([
      eq('héllo '),
      del('wörld'),
      add('wörlds'),
    ]);
    expect(wordDiff('привет мир', 'привет всем')).toEqual([eq('привет '), del('мир'), add('всем')]);
  });
  it('diffs by character with the char tokenizer', () => {
    expect(wordDiff('kitten', 'sitting', { tokenizer: 'char' })).toEqual([
      del('k'),
      add('s'),
      eq('itt'),
      del('e'),
      add('i'),
      eq('n'),
      add('g'),
    ]);
    expect(wordDiff('abc', 'abd', { tokenizer: 'char' })).toEqual([eq('ab'), del('c'), add('d')]);
  });
  it('does not fold whitespace between changes in char mode', () => {
    expect(wordDiff('a b', 'x y', { tokenizer: 'char' })).toEqual([
      del('a'),
      add('x'),
      eq(' '),
      del('b'),
      add('y'),
    ]);
    expect(wordDiff('a b', 'x y')).toEqual([del('a b'), add('x y')]);
  });
  it('never splits astral characters', () => {
    expect(wordDiff('a😀b', 'a😁b', { tokenizer: 'char' })).toEqual([
      eq('a'),
      del('😀'),
      add('😁'),
      eq('b'),
    ]);
  });
  it('preserves CRLF and tabs verbatim', () => {
    const a = 'one\r\n\ttwo';
    const b = 'one\r\n\tthree';
    const segs = wordDiff(a, b);
    expect(
      segs
        .filter((s) => s.kind !== 'add')
        .map((s) => s.text)
        .join(''),
    ).toBe(a);
    expect(
      segs
        .filter((s) => s.kind !== 'del')
        .map((s) => s.text)
        .join(''),
    ).toBe(b);
  });
  it('places deletions before additions within a change and merges adjacent segments', () => {
    const segs = wordDiff('a b c d', 'a x y d');
    expect(segs).toEqual([eq('a '), del('b c'), add('x y'), eq(' d')]);
  });
  it('is minimal for the classic Myers example (D = 5)', () => {
    // From "An O(ND) Difference Algorithm and Its Variations" (Myers, 1986).
    const segs = wordDiff('abcabba', 'cbabac', { tokenizer: 'char' });
    expect(segs).toEqual([del('ab'), eq('c'), add('b'), eq('ab'), del('b'), eq('a'), add('c')]);
    expect(segs.filter((s) => s.kind !== 'equal').reduce((n, s) => n + s.text.length, 0)).toBe(5);
  });
  it('handles completely different inputs', () => {
    expect(wordDiff('abc', 'xyz', { tokenizer: 'char' })).toEqual([del('abc'), add('xyz')]);
  });
  it('degrades gracefully but stays correct when the edit distance is enormous', () => {
    const a = Array.from({ length: 6000 }, (_, i) => `a${i}`).join(' ');
    const b = Array.from({ length: 6000 }, (_, i) => `b${i}`).join(' ');
    const segs = wordDiff(a, b);
    expect(
      segs
        .filter((s) => s.kind !== 'add')
        .map((s) => s.text)
        .join(''),
    ).toBe(a);
    expect(
      segs
        .filter((s) => s.kind !== 'del')
        .map((s) => s.text)
        .join(''),
    ).toBe(b);
  });
  it('diffs large files with a few scattered edits correctly', () => {
    const lines = Array.from({ length: 5000 }, (_, i) => `line ${i} value`);
    const edited = lines.slice();
    for (const i of [3, 1000, 2500, 4999]) edited[i] = `changed ${i}`;
    const a = lines.join('\n');
    const b = edited.join('\n');
    const segs = wordDiff(a, b);
    expect(
      segs
        .filter((s) => s.kind !== 'add')
        .map((s) => s.text)
        .join(''),
    ).toBe(a);
    expect(
      segs
        .filter((s) => s.kind !== 'del')
        .map((s) => s.text)
        .join(''),
    ).toBe(b);
    expect(segs.filter((s) => s.kind === 'del').length).toBeLessThanOrEqual(8);
    expect(segs.filter((s) => s.kind === 'equal').length).toBeLessThanOrEqual(9);
  });
});

describe('wordDiff on large inputs (line-anchored path)', () => {
  const make = (n: number): string[] =>
    Array.from({ length: n }, (_, i) => `row ${i}: alpha beta gamma`);
  const reassemble = (a: string, b: string): readonly WordDiffSegment[] => {
    const segs = wordDiff(a, b);
    expect(
      segs
        .filter((s) => s.kind !== 'add')
        .map((s) => s.text)
        .join(''),
    ).toBe(a);
    expect(
      segs
        .filter((s) => s.kind !== 'del')
        .map((s) => s.text)
        .join(''),
    ).toBe(b);
    return segs;
  };
  it('produces word-level changes inside changed lines', () => {
    const rows = make(8000);
    const edited = rows.slice();
    edited[4000] = 'row 4000: alpha DELTA gamma';
    const segs = reassemble(rows.join('\n'), edited.join('\n'));
    expect(segs.filter((s) => s.kind === 'del')).toEqual([{ kind: 'del', text: 'beta' }]);
    expect(segs.filter((s) => s.kind === 'add')).toEqual([{ kind: 'add', text: 'DELTA' }]);
  });
  it('handles inserted and removed lines, CRLF, and a missing final newline', () => {
    const rows = make(8000).map((r) => `${r}\r\n`);
    const edited = rows
      .slice(0, 100)
      .concat(['inserted line\r\n'], rows.slice(100, 7000), rows.slice(7001));
    edited[edited.length - 1] = (edited[edited.length - 1] ?? '').replace('\r\n', '');
    const segs = reassemble(rows.join(''), edited.join(''));
    expect(segs.some((s) => s.kind === 'add' && s.text.includes('inserted line'))).toBe(true);
  });
  it('handles one side empty and no newlines at all', () => {
    reassemble('', make(8000).join('\n'));
    reassemble(make(8000).join('\n'), '');
    reassemble('x'.repeat(60_000), 'y'.repeat(60_000));
  });
  it('reports a changed region of 100k+ characters coarsely instead of tokenising it', () => {
    // Every fifth line touched: the line pass exceeds its edit bound, so the whole middle is one region.
    const rows = make(8000);
    const edited = rows.map((r, i) => (i % 5 === 0 ? `${r} touched` : r));
    const segs = reassemble(rows.join('\n'), edited.join('\n'));
    expect(segs.map((s) => s.kind)).toEqual(['del', 'add', 'equal']);
  });
});
