import { posix } from 'node:path';

import { describe, expect, it } from 'vitest';

import { FakeClock, InMemoryFileSystem, RecordingLogger } from '@git-averse/testing';

import {
  lockScanBudget,
  mtimeSlackMs,
  removeNewLocks,
  scanLocks,
  type LockScope,
} from './locks.js';

const scope: LockScope = {
  files: ['/r/.git/packed-refs.lock', '/r/.git/config.lock'],
  dirs: ['/r/.git/refs'],
};

function setup() {
  const clock = new FakeClock();
  const fs = new InMemoryFileSystem({ clock });
  fs.seedDir('/r/.git/refs/remotes/origin');
  return { clock, fs, logger: new RecordingLogger() };
}

describe('scanLocks', () => {
  it('finds lock files in scope (files and recursive dirs) and nothing else', async () => {
    const { fs } = setup();
    fs.seed({
      '/r/.git/packed-refs.lock': '',
      '/r/.git/refs/remotes/origin/main.lock': '',
      '/r/.git/refs/remotes/origin/main': 'x',
      '/r/.git/refs/tags/deep/v1.lock': '',
      '/r/.git/index.lock': '',
    });
    const found = await scanLocks(fs, posix, scope);
    expect([...found].sort()).toEqual([
      '/r/.git/packed-refs.lock',
      '/r/.git/refs/remotes/origin/main.lock',
      '/r/.git/refs/tags/deep/v1.lock',
    ]);
  });

  it('skips missing directories and stops at the entry budget', async () => {
    const { fs } = setup();
    expect((await scanLocks(fs, posix, { files: [], dirs: ['/missing'] })).size).toBe(0);
    const many: Record<string, string> = {};
    for (let i = 0; i < lockScanBudget + 10; i++) many[`/big/r${String(i)}.lock`] = '';
    fs.seed(many);
    const found = await scanLocks(fs, posix, { files: [], dirs: ['/big'] });
    expect(found.size).toBeLessThan(lockScanBudget);
  });
});

describe('removeNewLocks', () => {
  it('removes only new in-scope locks written after the spawn; logs each', async () => {
    const { clock, fs, logger } = setup();
    fs.seed({ '/r/.git/config.lock': 'old', '/r/.git/refs/remotes/origin/old.lock': '' });
    const before = await scanLocks(fs, posix, scope);
    const spawnedAt = clock.now();
    await clock.advance(10);
    fs.seed({
      '/r/.git/packed-refs.lock': '',
      '/r/.git/refs/remotes/origin/main.lock': '',
      '/r/.git/index.lock': '',
    });
    const removed = await removeNewLocks(fs, posix, logger, scope, before, spawnedAt);
    expect([...removed].sort()).toEqual([
      '/r/.git/packed-refs.lock',
      '/r/.git/refs/remotes/origin/main.lock',
    ]);
    expect(await fs.exists('/r/.git/config.lock')).toBe(true);
    expect(await fs.exists('/r/.git/refs/remotes/origin/old.lock')).toBe(true);
    expect(await fs.exists('/r/.git/index.lock')).toBe(true);
    expect(logger.records.filter((r) => r.msg === 'remote.lock.removed')).toHaveLength(2);
  });

  it('keeps a new lock whose mtime predates the spawn (beyond the slack)', async () => {
    const { clock, fs, logger } = setup();
    fs.seed({ '/r/.git/packed-refs.lock': '' });
    await clock.advance(mtimeSlackMs + 1000);
    const removed = await removeNewLocks(fs, posix, logger, scope, new Set(), clock.now());
    expect(removed).toEqual([]);
  });

  it('logs and keeps going when a removal fails', async () => {
    const { clock, fs, logger } = setup();
    const spawnedAt = clock.now();
    fs.seed({ '/r/.git/packed-refs.lock': '' });
    fs.failNext('remove', 'Io');
    const removed = await removeNewLocks(fs, posix, logger, scope, new Set(), spawnedAt);
    expect(removed).toEqual([]);
    expect(logger.records.some((r) => r.msg === 'remote.lock.removeFailed')).toBe(true);
  });
});
