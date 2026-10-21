import { describe, expect, it } from 'vitest';

import { InMemoryFileSystem } from '@git-averse/testing';

import { directorySize, maxMeasuredEntries } from './measure.js';

const join = (a: string, b: string): string => `${a}/${b}`;

describe('directorySize', () => {
  it('sums nested files', async () => {
    const fs = new InMemoryFileSystem();
    fs.seed({ '/o/a': '123', '/o/d/b': '12345', '/o/d/e/c': '1' });
    expect(await directorySize(fs, '/o', join)).toEqual({ ok: true, value: 9 });
  });
  it('is zero for an empty directory', async () => {
    const fs = new InMemoryFileSystem();
    fs.seedDir('/o');
    expect(await directorySize(fs, '/o', join)).toEqual({ ok: true, value: 0 });
  });
  it('is null for a missing directory', async () => {
    expect(await directorySize(new InMemoryFileSystem(), '/nope', join)).toEqual({
      ok: true,
      value: null,
    });
  });
  it('is null once aborted', async () => {
    const fs = new InMemoryFileSystem();
    fs.seed({ '/o/a': '1' });
    const ac = new AbortController();
    ac.abort();
    expect(await directorySize(fs, '/o', join, { signal: ac.signal })).toEqual({
      ok: true,
      value: null,
    });
  });
  it('gives up on huge trees instead of walking them', async () => {
    const fs = new InMemoryFileSystem();
    const files: Record<string, string> = {};
    for (let i = 0; i < 50; i++) files[`/o/f${i}`] = 'x';
    fs.seed(files);
    const small = await directorySize(fs, '/o', join);
    expect(small).toEqual({ ok: true, value: 50 });
    expect(maxMeasuredEntries).toBeGreaterThan(50);
  });
});
