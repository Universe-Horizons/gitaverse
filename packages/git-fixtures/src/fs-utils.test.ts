import { mkdtemp, stat, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';

import { describe, expect, it, vi } from 'vitest';

import { keepTemporaryFiles, removeWithRetry } from './fs-utils.js';

const codeError = (code: string): NodeJS.ErrnoException => Object.assign(new Error(code), { code });

describe('removeWithRetry', () => {
  it('retries EBUSY and succeeds once the handle is released', async () => {
    let calls = 0;
    const sleep = vi.fn(() => Promise.resolve());
    await removeWithRetry('/x', {
      remove: () => {
        calls += 1;
        return calls < 3 ? Promise.reject(codeError('EBUSY')) : Promise.resolve();
      },
      sleep,
    });
    expect(calls).toBe(3);
    expect(sleep).toHaveBeenCalledTimes(2);
  });

  it('backs off exponentially and caps the delay at one second', async () => {
    const delays: number[] = [];
    await expect(
      removeWithRetry('/x', {
        attempts: 8,
        delayMs: 300,
        remove: () => Promise.reject(codeError('EBUSY')),
        sleep: (ms) => {
          delays.push(ms);
          return Promise.resolve();
        },
      }),
    ).rejects.toMatchObject({ code: 'EBUSY' });
    expect(delays).toEqual([300, 600, 1000, 1000, 1000, 1000, 1000]);
  });

  it.each(['EPERM', 'ENOTEMPTY', 'EACCES'])('also retries %s', async (code) => {
    let calls = 0;
    await removeWithRetry('/x', {
      remove: () => (++calls === 1 ? Promise.reject(codeError(code)) : Promise.resolve()),
      sleep: () => Promise.resolve(),
    });
    expect(calls).toBe(2);
  });

  it('gives up after the configured attempts and rethrows the last error', async () => {
    const remove = vi.fn(() => Promise.reject(codeError('EBUSY')));
    await expect(
      removeWithRetry('/x', { attempts: 3, remove, sleep: () => Promise.resolve() }),
    ).rejects.toMatchObject({ code: 'EBUSY' });
    expect(remove).toHaveBeenCalledTimes(3);
  });

  it('does not retry unrelated errors', async () => {
    const remove = vi.fn(() => Promise.reject(codeError('EIO')));
    await expect(
      removeWithRetry('/x', { remove, sleep: () => Promise.resolve() }),
    ).rejects.toMatchObject({ code: 'EIO' });
    expect(remove).toHaveBeenCalledTimes(1);
  });

  it('does not retry errors without a code', async () => {
    const remove = vi.fn(() => Promise.reject(new Error('boom')));
    await expect(removeWithRetry('/x', { remove })).rejects.toThrow('boom');
    expect(remove).toHaveBeenCalledTimes(1);
  });

  it('attempts at least once even with attempts: 0', async () => {
    const remove = vi.fn(() => Promise.resolve());
    await removeWithRetry('/x', { attempts: 0, remove });
    expect(remove).toHaveBeenCalledTimes(1);
  });

  it('really removes a directory tree and tolerates a missing path', async () => {
    const dir = await mkdtemp(join(tmpdir(), 'fx-rm-'));
    await writeFile(join(dir, 'f'), 'x');
    await removeWithRetry(dir);
    await expect(stat(dir)).rejects.toMatchObject({ code: 'ENOENT' });
    await expect(removeWithRetry(dir)).resolves.toBeUndefined();
  });

  it('uses the real sleep between attempts when none is injected', async () => {
    let calls = 0;
    await removeWithRetry('/x', {
      delayMs: 1,
      remove: () => (++calls === 1 ? Promise.reject(codeError('EBUSY')) : Promise.resolve()),
    });
    expect(calls).toBe(2);
  });
});

describe('keepTemporaryFiles', () => {
  it('is true only for GIT_AVERSE_TEST_KEEP_TMP=1', () => {
    expect(keepTemporaryFiles({ GIT_AVERSE_TEST_KEEP_TMP: '1' })).toBe(true);
    expect(keepTemporaryFiles({ GIT_AVERSE_TEST_KEEP_TMP: '0' })).toBe(false);
    expect(keepTemporaryFiles({})).toBe(false);
  });
});
