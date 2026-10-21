import { describe, expect, it } from 'vitest';

import {
  fuzzyMatch,
  foldText,
  isSubsequence,
  maxDpLength,
  maxTokenLength,
  maxTokens,
  nameStartOf,
  queryTokens,
  rangesOf,
} from './fuzzy.js';

const m = (text: string, query: string) => fuzzyMatch(text, queryTokens(query));
const score = (text: string, query: string): number => m(text, query)?.score ?? Number.NaN;
const highlighted = (text: string, query: string): string => {
  const r = m(text, query);
  if (r === undefined) return '<none>';
  let out = '';
  let at = 0;
  for (const [s, e] of r.ranges) {
    out += `${text.slice(at, s)}[${text.slice(s, e)}]`;
    at = e;
  }
  return out + text.slice(at);
};

describe('queryTokens', () => {
  it('splits on white space, folds case and ignores empties', () => {
    expect(queryTokens('  Git   PUSH\t')).toEqual([
      { raw: 'Git', folded: 'git' },
      { raw: 'PUSH', folded: 'push' },
    ]);
    expect(queryTokens('   ')).toEqual([]);
    expect(queryTokens('')).toEqual([]);
  });

  it('limits token length and count', () => {
    const long = queryTokens('x'.repeat(500))[0];
    expect(long?.raw).toHaveLength(maxTokenLength);
    expect(
      queryTokens(Array.from({ length: 20 }, (_, i) => `t${String(i)}`).join(' ')),
    ).toHaveLength(maxTokens);
  });

  it('normalises to NFC so composed and decomposed forms are the same query', () => {
    expect(queryTokens('é')[0]?.raw).toBe('é');
  });
});

describe('foldText', () => {
  it('lower-cases without changing the length', () => {
    expect(foldText('ABC')).toBe('abc');
    expect(foldText('ÄÖÜ')).toBe('äöü');
    // U+0130 lower-cases to two code units: it is kept so that offsets stay valid.
    const s = 'İstanbul';
    expect(foldText(s)).toHaveLength(s.length);
    // Astral characters keep their length.
    expect(foldText('𐐀x')).toHaveLength(3);
  });
});

describe('isSubsequence', () => {
  it('checks order, not adjacency', () => {
    expect(isSubsequence('abc', 'a-b-c')).toBe(true);
    expect(isSubsequence('acb', 'a-b-c')).toBe(false);
    expect(isSubsequence('', 'x')).toBe(true);
    expect(isSubsequence('aa', 'a')).toBe(false);
  });
});

describe('nameStartOf', () => {
  it('finds the last segment with either separator', () => {
    expect(nameStartOf('a/b/c.ts')).toBe(4);
    expect(nameStartOf('a\\b')).toBe(2);
    expect(nameStartOf('plain')).toBe(0);
    expect(nameStartOf('dir/')).toBe(4);
  });
});

describe('rangesOf', () => {
  it('merges adjacent positions and sorts them', () => {
    expect(rangesOf([5, 1, 2, 3, 7, 6])).toEqual([
      [1, 4],
      [5, 8],
    ]);
    expect(rangesOf([2, 2])).toEqual([[2, 3]]);
    expect(rangesOf([])).toEqual([]);
  });
});

describe('fuzzyMatch', () => {
  it('matches subsequences case-insensitively and rejects others', () => {
    expect(m('Branch: Create', 'brcr')).toBeDefined();
    expect(m('Branch: Create', 'BRCR')).toBeDefined();
    expect(m('Branch: Create', 'xyz')).toBeUndefined();
    expect(m('abc', 'abcd')).toBeUndefined();
  });

  it('matches everything with an empty query', () => {
    expect(fuzzyMatch('anything', [])).toEqual({ score: 0, ranges: [] });
  });

  it('requires every token and adds their scores', () => {
    expect(m('Git: Push to remote', 'git push')).toBeDefined();
    expect(m('Git: Push to remote', 'git zzz')).toBeUndefined();
    expect(score('Git: Push', 'git push')).toBeGreaterThan(score('Git: Push', 'git'));
  });

  it('reports ranges for highlighting', () => {
    expect(highlighted('src/app/main.ts', 'main')).toBe('src/app/[main].ts');
    expect(highlighted('Create Branch', 'cb')).toBe('[C]reate [B]ranch');
    expect(highlighted('abc', 'ac')).toBe('[a]b[c]');
  });

  it('prefers exact, then prefix, then word-boundary, then scattered matches', () => {
    const exact = score('main', 'main');
    const prefix = score('main-menu', 'main');
    const boundary = score('the-main', 'main');
    const inside = score('domain', 'main');
    expect(exact).toBeGreaterThan(prefix);
    expect(prefix).toBeGreaterThan(boundary);
    expect(boundary).toBeGreaterThan(inside);
    expect(score('a_x_i_o_m', 'axiom')).toBeLessThan(score('axiom', 'axiom'));
  });

  it('prefers consecutive matches over scattered ones', () => {
    expect(score('foobar', 'oba')).toBeGreaterThan(score('foxoxbxaxr', 'oba'));
  });

  it('prefers camelCase and separator boundaries', () => {
    expect(score('fooBarBaz', 'fbb')).toBeGreaterThan(score('foobarbaz', 'fbb'));
    expect(score('foo-bar-baz', 'fbb')).toBeGreaterThan(score('foobarbaz', 'fbb'));
  });

  it('prefers the file name over directories', () => {
    expect(score('lib/util.ts', 'util')).toBeGreaterThan(score('util/lib.ts', 'util'));
    expect(score('a/readme.md', 'readme')).toBeGreaterThan(score('a/xreadmex.md', 'readme'));
    expect(highlighted('docs/guide/readme.md', 'readme')).toBe('docs/guide/[readme].md');
  });

  it('gives an exact-case match a small edge', () => {
    expect(score('Readme', 'Readme')).toBeGreaterThan(score('readme', 'Readme'));
  });

  it('chooses the best alignment, not the leftmost one', () => {
    // Greedy would take the first "a" and "b" of "a_b" ; the best alignment is "ab" at the end.
    expect(highlighted('a_b/ab', 'ab')).toBe('a_b/[ab]');
  });

  it('handles repeated characters', () => {
    expect(highlighted('aaa', 'aa')).toBe('[aa]a');
    expect(m('a', 'aa')).toBeUndefined();
  });

  it('compares unicode per code unit and keeps ranges valid for astral characters', () => {
    expect(highlighted('naïve café', 'caf')).toBe('naïve [caf]é');
    const r = m('x😀y', '😀');
    expect(r?.ranges).toEqual([[1, 3]]);
    expect(m('日本語のファイル', '本語')?.ranges).toEqual([[1, 3]]);
    // Accents are not folded.
    expect(m('cafe', 'café')).toBeUndefined();
  });

  it('is not confused by CRLF or control characters in the text', () => {
    expect(m('line1\r\nline2', 'l2')).toBeDefined();
    expect(m('a\u0000b', 'ab')).toBeDefined();
  });

  it('scores long texts greedily and still reports valid ranges', () => {
    const text = `${'x'.repeat(maxDpLength + 50)}/needle.ts`;
    const r = m(text, 'needle');
    expect(r).toBeDefined();
    const [s, e] = r?.ranges[0] ?? [0, 0];
    expect(text.slice(s, e)).toBe('needle');
    expect(m('y'.repeat(600), 'z')).toBeUndefined();
    // A scattered match in a long text.
    const scattered = fuzzyMatch(`${'a'.repeat(300)}-b-${'c'.repeat(300)}`, queryTokens('abc'));
    expect(scattered?.ranges.length).toBeGreaterThan(1);
  });

  it('is deterministic', () => {
    const a = m('src/application/search/search-index.ts', 'sasi');
    const b = m('src/application/search/search-index.ts', 'sasi');
    expect(a).toEqual(b);
  });

  it('handles a query as long as the text', () => {
    expect(highlighted('abcdef', 'abcdef')).toBe('[abcdef]');
    expect(m('abc', 'x'.repeat(100))).toBeUndefined();
  });

  it('scores the same with and without ranges', () => {
    const tokens = queryTokens('sa se');
    for (const text of [
      'src/application/search/search-index.ts',
      `${'q'.repeat(300)}/sa/se`,
      'no',
    ]) {
      const a = fuzzyMatch(text, tokens);
      const b = fuzzyMatch(text, tokens, foldText(text), false);
      expect(b?.score).toBe(a?.score);
      expect(b?.ranges).toEqual(a === undefined ? undefined : []);
    }
  });
});
