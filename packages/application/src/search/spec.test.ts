import { describe, expect, it } from 'vitest';

import { and, idStartsWith, inRepoOrGlobal, kindIs, not, or, spec } from './spec.js';
import type { SearchEntry } from './types.js';

const file = (id: string, repo?: string): SearchEntry => ({
  kind: 'file',
  id,
  label: id,
  ...(repo === undefined ? {} : { repo: repo as never }),
});
const tag: SearchEntry = { kind: 'tag', id: 'v1', label: 'v1' };

describe('specifications', () => {
  it('wraps a function', () => {
    expect(spec((n: number) => n > 1).isSatisfiedBy(2)).toBe(true);
    expect(spec((n: number) => n > 1).isSatisfiedBy(1)).toBe(false);
  });

  it('combines with and, or and not (including the empty cases)', () => {
    const yes = spec(() => true);
    const no = spec(() => false);
    expect(and().isSatisfiedBy(1)).toBe(true);
    expect(or().isSatisfiedBy(1)).toBe(false);
    expect(and(yes, yes).isSatisfiedBy(1)).toBe(true);
    expect(and(yes, no).isSatisfiedBy(1)).toBe(false);
    expect(or(no, yes).isSatisfiedBy(1)).toBe(true);
    expect(or(no, no).isSatisfiedBy(1)).toBe(false);
    expect(not(no).isSatisfiedBy(1)).toBe(true);
    expect(not(not(yes)).isSatisfiedBy(1)).toBe(true);
  });

  it('short-circuits', () => {
    let calls = 0;
    const counting = spec(() => {
      calls++;
      return true;
    });
    or(counting, counting).isSatisfiedBy(1);
    expect(calls).toBe(1);
  });

  it('kindIs selects kinds', () => {
    expect(kindIs('file', 'tag').isSatisfiedBy(tag)).toBe(true);
    expect(kindIs('file').isSatisfiedBy(tag)).toBe(false);
    expect(kindIs().isSatisfiedBy(tag)).toBe(false);
  });

  it('inRepoOrGlobal keeps one repository and untied entries', () => {
    const s = inRepoOrGlobal('r1' as never);
    expect(s.isSatisfiedBy(file('a', 'r1'))).toBe(true);
    expect(s.isSatisfiedBy(file('a', 'r2'))).toBe(false);
    expect(s.isSatisfiedBy(tag)).toBe(true);
  });

  it('idStartsWith matches id prefixes', () => {
    expect(idStartsWith('src/').isSatisfiedBy(file('src/a.ts'))).toBe(true);
    expect(idStartsWith('src/').isSatisfiedBy(file('lib/a.ts'))).toBe(false);
    expect(and(kindIs('file'), idStartsWith('src/')).isSatisfiedBy(file('src/x'))).toBe(true);
  });
});
