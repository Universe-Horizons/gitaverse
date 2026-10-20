import { describe, expect, it } from 'vitest';

import { changeAreas, conflictKinds, statusCodes, zeroGenerations } from './records.js';

describe('records constants', () => {
  it('zeroGenerations has every area at 0 and returns fresh objects', () => {
    const g = zeroGenerations();
    expect(Object.keys(g).sort()).toEqual([...changeAreas].sort());
    expect(Object.values(g).every((v) => v === 0)).toBe(true);
    expect(zeroGenerations()).not.toBe(g);
  });

  it('changeAreas matches the specified set', () => {
    expect([...changeAreas]).toEqual([
      'refs',
      'head',
      'index',
      'worktree',
      'stash',
      'config',
      'opState',
      'objects',
    ]);
  });

  it('statusCodes and conflictKinds are unique', () => {
    expect(new Set(statusCodes).size).toBe(statusCodes.length);
    expect(conflictKinds).toHaveLength(7);
    expect(new Set(conflictKinds).size).toBe(7);
  });
});
