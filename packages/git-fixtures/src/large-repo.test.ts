import { describe, expect, it } from 'vitest';

import {
  cacheKey,
  fastImportStream,
  LargeRepoGenerator,
  type LargeRepoOptions,
} from './large-repo.js';

const base: LargeRepoOptions = {
  commits: 20,
  branches: 3,
  files: 10,
  seed: 1,
  cacheDir: '/unused',
};
const stream = (o: LargeRepoOptions): string => [...fastImportStream(o)].join('');

describe('cacheKey', () => {
  it('is stable and ignores cacheDir', () => {
    expect(cacheKey(base)).toBe(cacheKey({ ...base, cacheDir: '/elsewhere' }));
    expect(cacheKey(base)).toMatch(/^[0-9a-f]{16}$/);
  });

  it.each([{ commits: 21 }, { branches: 4 }, { files: 11 }, { seed: 2 }])(
    'changes with %j',
    (change) => {
      expect(cacheKey({ ...base, ...change })).not.toBe(cacheKey(base));
    },
  );
});

describe('fastImportStream', () => {
  it('is deterministic for a seed and differs between seeds', () => {
    expect(stream(base)).toBe(stream(base));
    expect(stream({ ...base, seed: 2 })).not.toBe(stream(base));
  });

  it('emits one commit block per commit and one reset per branch', () => {
    const s = stream(base);
    expect(s.match(/^commit refs\/heads\/main$/gm)).toHaveLength(20);
    expect(s.match(/^reset refs\/heads\/feature-\d+$/gm)).toHaveLength(3);
  });

  it('the first commit creates every file, later commits chain with from', () => {
    const s = stream(base);
    expect(s.match(/^M 100644 inline /gm)?.length).toBeGreaterThanOrEqual(10 + 19);
    expect(s).not.toMatch(/mark :1\n[^]*?\nfrom :0/);
    expect(s).toContain('from :19\n');
  });

  it('data lengths count bytes, not characters', () => {
    const s = stream({ ...base, commits: 1, files: 1 });
    const m = /data (\d+)\n(commit 1\n)/.exec(s);
    expect(Number(m?.[1])).toBe(Buffer.byteLength('commit 1\n'));
  });

  it('branches point at existing marks', () => {
    const marks = [...stream(base).matchAll(/^from :(\d+)$/gm)].map((m) => Number(m[1]));
    for (const m of marks) {
      expect(m).toBeGreaterThanOrEqual(1);
      expect(m).toBeLessThanOrEqual(20);
    }
  });

  it('works without branches', () => {
    expect(stream({ ...base, branches: 0 })).not.toContain('reset ');
  });
});

describe('LargeRepoGenerator option validation', () => {
  const fake = {} as never;
  it.each([
    [{ commits: 0 }, /commits/],
    [{ commits: 1.5 }, /commits/],
    [{ branches: -1 }, /branches/],
    [{ files: 0 }, /files/],
    [{ seed: -1 }, /seed/],
  ])('rejects %j', async (bad, message) => {
    await expect(LargeRepoGenerator.generate({ ...base, ...bad }, fake)).rejects.toThrow(message);
  });
});
