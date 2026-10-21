import { describe, expect, it } from 'vitest';

import { changeAreas, zeroGenerations } from '@git-averse/domain';

import { GenerationClock } from './generation-clock.js';

describe('GenerationClock', () => {
  it('starts at zero for every area', () => {
    expect(new GenerationClock().current()).toEqual(zeroGenerations());
  });

  it('bumps each listed area once, duplicates included', () => {
    const g = new GenerationClock();
    const next = g.bump(['refs', 'refs', 'head']);
    expect(next).toEqual({ ...zeroGenerations(), refs: 1, head: 1 });
    expect(g.current()).toBe(next);
  });

  it('returns frozen snapshots that later bumps do not change', () => {
    const g = new GenerationClock();
    const before = g.current();
    g.bump(['index']);
    expect(before.index).toBe(0);
    expect(Object.isFrozen(before)).toBe(true);
    expect(Object.isFrozen(g.current())).toBe(true);
  });

  it('an empty bump returns the same snapshot', () => {
    const g = new GenerationClock();
    g.bump(['stash']);
    const snap = g.current();
    expect(g.bump([])).toBe(snap);
  });

  it('changedSince compares only the requested areas', () => {
    const g = new GenerationClock();
    const seen = g.current();
    g.bump(['worktree']);
    expect(g.changedSince(seen)).toBe(true);
    expect(g.changedSince(seen, ['worktree'])).toBe(true);
    expect(g.changedSince(seen, ['refs', 'head'])).toBe(false);
    expect(g.changedSince(g.current())).toBe(false);
  });

  it('counters are monotonic over many bumps of every area', () => {
    const g = new GenerationClock();
    for (let i = 1; i <= 50; i++) {
      const prev = g.current();
      const next = g.bump(changeAreas.filter((_, j) => (i + j) % 3 === 0));
      for (const a of changeAreas) expect(next[a]).toBeGreaterThanOrEqual(prev[a]);
    }
  });
});
