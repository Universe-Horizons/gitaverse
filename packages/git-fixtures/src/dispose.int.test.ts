import { open, stat } from 'node:fs/promises';
import { join } from 'node:path';

import { describe, expect, it } from 'vitest';

import { RepoFixture } from './builder.js';
import { makeIsolatedGitEnv } from './env.js';
import { skipUnlessOs } from './skip.js';

describe('dispose with an open handle', () => {
  it('on Windows retries EBUSY until the handle is released', async () => {
    skipUnlessOs('win32');
    const env = await makeIsolatedGitEnv();
    const repo = await RepoFixture.in(env)
      .commit('a', { files: { 'held.txt': '1' } })
      .build();
    const handle = await open(join(repo.path, 'held.txt'), 'r');
    const release = new Promise<void>((resolve) => {
      setTimeout(() => {
        void handle.close().then(resolve);
      }, 150);
    });
    await repo.dispose();
    await release;
    await expect(stat(repo.path)).rejects.toMatchObject({ code: 'ENOENT' });
    await env.dispose();
  });

  it('on POSIX an open handle does not prevent removal', async () => {
    skipUnlessOs('linux', 'darwin');
    const env = await makeIsolatedGitEnv();
    const repo = await RepoFixture.in(env)
      .commit('a', { files: { 'held.txt': '1' } })
      .build();
    const handle = await open(join(repo.path, 'held.txt'), 'r');
    try {
      await repo.dispose();
      await expect(stat(repo.path)).rejects.toMatchObject({ code: 'ENOENT' });
    } finally {
      await handle.close();
      await env.dispose();
    }
  });
});
