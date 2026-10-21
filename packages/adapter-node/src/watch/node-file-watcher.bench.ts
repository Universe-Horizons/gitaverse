/**
 * Watcher readiness on a generated tree: time until `watchWorktree` resolves (the native
 * subscription is live). 100k files with `GIT_AVERSE_TEST_LARGE=1`, 10k otherwise.
 */
import { mkdir, mkdtemp, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';

import { afterAll, beforeAll, bench, describe } from 'vitest';

import { createLogger } from '@git-averse/kernel';

import { NodeFileWatcher } from './node-file-watcher.js';

const fileCount = process.env['GIT_AVERSE_TEST_LARGE'] === '1' ? 100_000 : 10_000;
const perDir = 100;
let root = '';

beforeAll(async () => {
  root = await mkdtemp(join(tmpdir(), 'ga-watch-bench-'));
  for (let d = 0; d < fileCount / perDir; d++) {
    const dir = join(root, `pkg${String(d % 50)}`, `dir${String(d)}`);
    await mkdir(dir, { recursive: true });
    await Promise.all(
      Array.from({ length: perDir }, (_, f) => writeFile(join(dir, `f${String(f)}.ts`), '')),
    );
  }
  await mkdir(join(root, 'node_modules', 'big'), { recursive: true });
}, 600_000);

afterAll(async () => {
  await rm(root, { recursive: true, force: true });
});

const logger = createLogger([], 'silent');

describe(`watcher readiness (${String(fileCount)} files, ${process.platform})`, () => {
  for (const backend of ['parcel', 'fs'] as const) {
    bench(
      `${backend}: watchWorktree until ready`,
      async () => {
        const watcher = new NodeFileWatcher(logger, { preferBackend: backend });
        const r = await watcher.watchWorktree(root, { ignore: ['node_modules'] }, () => undefined);
        if (!r.ok) throw new Error(r.error.message.fallback);
        r.value.release();
      },
      { iterations: 5 },
    );
  }

  bench(
    'git dir: watchGitDir until ready',
    async () => {
      const watcher = new NodeFileWatcher(logger);
      const r = await watcher.watchGitDir(root, root, () => undefined);
      if (!r.ok) throw new Error(r.error.message.fallback);
      r.value.release();
    },
    { iterations: 20 },
  );
});
