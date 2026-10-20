import { describe, expect, it } from 'vitest';

import { SingleValueCache } from './single-value-cache.js';

describe('SingleValueCache', () => {
  it('starts empty and stores a value read at unchanged generations', () => {
    const cache = new SingleValueCache<string>();
    expect(cache.get()).toBeUndefined();
    const g = { refs: 1, head: 2 };
    expect(cache.setIfUnchanged('v1', g, { ...g })).toBe(true);
    expect(cache.get()).toEqual({ value: 'v1', generations: g });
  });

  it('rejects a read that raced with a change in a compared area', () => {
    const cache = new SingleValueCache<string>();
    expect(cache.setIfUnchanged('stale', { refs: 1, head: 1 }, { refs: 2, head: 1 })).toBe(false);
    expect(cache.get()).toBeUndefined();
  });

  it('treats an area present on only one side as changed', () => {
    const cache = new SingleValueCache<string>();
    expect(cache.setIfUnchanged('x', { refs: 1 }, { refs: 1, head: 0 })).toBe(false);
    expect(cache.setIfUnchanged('x', { refs: 1, head: 0 }, { refs: 1 })).toBe(false);
  });

  it('compares only the configured areas', () => {
    const cache = new SingleValueCache<string>({ areas: ['refs'] });
    expect(cache.setIfUnchanged('v', { refs: 3, worktree: 1 }, { refs: 3, worktree: 9 })).toBe(
      true,
    );
    expect(cache.setIfUnchanged('w', { refs: 3, worktree: 1 }, { refs: 4, worktree: 1 })).toBe(
      false,
    );
    expect(cache.get()?.value).toBe('v');
  });

  it('never lets an older read overwrite a fresher cached value', () => {
    const cache = new SingleValueCache<string>();
    expect(cache.setIfUnchanged('new', { refs: 5 }, { refs: 5 })).toBe(true);
    expect(cache.setIfUnchanged('old', { refs: 4 }, { refs: 4 })).toBe(false);
    expect(cache.get()?.value).toBe('new');
    expect(cache.setIfUnchanged('same-gen', { refs: 5 }, { refs: 5 })).toBe(true);
    expect(cache.get()?.value).toBe('same-gen');
    expect(cache.setIfUnchanged('newer', { refs: 6 }, { refs: 6 })).toBe(true);
  });

  it('ignores areas missing from the cached entry when checking freshness', () => {
    const cache = new SingleValueCache<string>({ areas: ['refs', 'head'] });
    expect(cache.setIfUnchanged('a', { refs: 5 }, { refs: 5 })).toBe(true);
    expect(cache.setIfUnchanged('b', { refs: 5, head: 1 }, { refs: 5, head: 1 })).toBe(true);
  });

  it('invalidate empties the cache', () => {
    const cache = new SingleValueCache<number>();
    cache.setIfUnchanged(1, { a: 1 }, { a: 1 });
    cache.invalidate();
    expect(cache.get()).toBeUndefined();
    expect(cache.setIfUnchanged(0, { a: 0 }, { a: 0 })).toBe(true);
  });

  it('does not alias the areas option', () => {
    const areas = ['refs'];
    const cache = new SingleValueCache<string>({ areas });
    areas.push('head');
    expect(cache.setIfUnchanged('v', { refs: 1, head: 1 }, { refs: 1, head: 2 })).toBe(true);
  });
});
