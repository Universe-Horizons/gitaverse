import { mkdir, writeFile } from 'node:fs/promises';
import { join } from 'node:path';

import { afterAll, afterEach, beforeAll, beforeEach, describe, expect, it } from 'vitest';

import {
  makeIsolatedGitEnv,
  RepoFixture,
  type IsolatedGitEnv,
  type Repo,
} from '@git-averse/git-fixtures';
import type { Release } from '@git-averse/kernel';
import type { WatchBatch } from '@git-averse/ports';

import { eventually, makeTempDir, recordingLogger } from '../__fixtures__/helpers.js';

import { NodeFileWatcher } from './node-file-watcher.js';

function collector(): {
  readonly batches: WatchBatch[];
  readonly cb: (b: WatchBatch) => void;
  has(p: string): boolean;
  all(): Set<string>;
} {
  const batches: WatchBatch[] = [];
  return {
    batches,
    cb: (b) => {
      batches.push(b);
    },
    has: (p) => batches.some((b) => b.paths.includes(p)),
    all: () => new Set(batches.flatMap((b) => b.paths)),
  };
}

/** Writes until the watcher reports it (the first write of a test, right after the watch starts). */
async function writeUntilSeen(path: string, seen: () => boolean): Promise<void> {
  let n = 0;
  await eventually(
    async () => {
      if (seen()) return true;
      await writeFile(path, `v${String(n++)}\n`);
      return false;
    },
    { timeoutMs: 5000, intervalMs: 100, message: `no event for ${path}` },
  );
}

describe.each(['parcel', 'fs'] as const)('worktree watching (%s backend)', (backend) => {
  let tmp: { readonly path: string; dispose(): Promise<void> };
  const releases: Release[] = [];
  beforeEach(async () => {
    tmp = await makeTempDir();
  });
  afterEach(async () => {
    for (const r of releases.splice(0)) r.release();
    await tmp.dispose();
  });

  it('a file write produces a batch containing the path', async () => {
    const watcher = new NodeFileWatcher(recordingLogger().logger, { preferBackend: backend });
    const c = collector();
    await mkdir(join(tmp.path, 'src dir ü'));
    const r = await watcher.watchWorktree(tmp.path, { ignore: [] }, c.cb);
    expect(r.ok).toBe(true);
    if (!r.ok) return;
    releases.push(r.value);
    expect(watcher.backend).toBe(backend);
    const file = join(tmp.path, 'src dir ü', 'naïve file.txt');
    await writeUntilSeen(file, () => c.has(file));
  });

  it('ignores node_modules and .git natively', async () => {
    await mkdir(join(tmp.path, 'node_modules', 'pkg'), { recursive: true });
    await mkdir(join(tmp.path, '.git'), { recursive: true });
    const watcher = new NodeFileWatcher(recordingLogger().logger, { preferBackend: backend });
    const c = collector();
    const r = await watcher.watchWorktree(tmp.path, { ignore: ['node_modules'] }, c.cb);
    if (!r.ok) throw new Error('watch failed');
    releases.push(r.value);
    await writeFile(join(tmp.path, 'node_modules', 'pkg', 'index.js'), 'x');
    await writeFile(join(tmp.path, '.git', 'index'), 'x');
    const marker = join(tmp.path, 'marker.txt');
    await writeUntilSeen(marker, () => c.has(marker));
    // Give ignored events (if any leaked) time to arrive after the marker batch.
    await writeFile(join(tmp.path, 'node_modules', 'pkg', 'index.js'), 'y');
    await new Promise((res) => setTimeout(res, 200));
    const paths = [...c.all()];
    expect(paths.filter((p) => p.includes('node_modules'))).toEqual([]);
    expect(paths.filter((p) => p.includes(join(tmp.path, '.git')))).toEqual([]);
  });

  it('flags overflow on a burst larger than maxBatchPaths', async () => {
    const watcher = new NodeFileWatcher(recordingLogger().logger, {
      preferBackend: backend,
      maxBatchPaths: 50,
      coalesceMs: 200,
    });
    const c = collector();
    const r = await watcher.watchWorktree(tmp.path, { ignore: [] }, c.cb);
    if (!r.ok) throw new Error('watch failed');
    releases.push(r.value);
    await eventually(
      async () => {
        await Promise.all(
          Array.from({ length: 300 }, (_, i) =>
            writeFile(join(tmp.path, `f${String(i)}.txt`), String(Date.now())),
          ),
        );
        await new Promise((res) => setTimeout(res, 250));
        return c.batches.some((b) => b.overflow && b.paths.length === 0);
      },
      { timeoutMs: 5000, intervalMs: 0, message: 'no overflow batch' },
    );
  });

  it('stops delivering after release', async () => {
    const watcher = new NodeFileWatcher(recordingLogger().logger, { preferBackend: backend });
    const c = collector();
    const r = await watcher.watchWorktree(tmp.path, { ignore: [] }, c.cb);
    if (!r.ok) throw new Error('watch failed');
    const first = join(tmp.path, 'first');
    await writeUntilSeen(first, () => c.has(first));
    r.value.release();
    r.value.release();
    await new Promise((res) => setTimeout(res, 100));
    const count = c.batches.length;
    await writeFile(join(tmp.path, 'after'), 'x');
    await new Promise((res) => setTimeout(res, 300));
    expect(c.batches.length).toBe(count);
  });

  // On Linux, @parcel/watcher (inotify) watches a new directory only after it saw it being
  // created, so a subdirectory made in between was missed (about 5 % of `mkdir -p` runs) and
  // never watched. The adapter covers that gap; each round below writes exactly once per file,
  // so a missed directory or a lost event fails the test instead of being retried away.
  it('sees every write in nested directories created after the watch started', async () => {
    const watcher = new NodeFileWatcher(recordingLogger().logger, {
      preferBackend: backend,
      coalesceMs: 10,
    });
    const c = collector();
    const r = await watcher.watchWorktree(tmp.path, { ignore: [] }, c.cb);
    if (!r.ok) throw new Error('watch failed');
    releases.push(r.value);
    expect(watcher.backend).toBe(backend);
    const rounds = 25;
    for (let i = 0; i < rounds; i++) {
      const deepest = join(tmp.path, `later${String(i)}`, 'deeper', 'deepest');
      await mkdir(deepest, { recursive: true });
      // Written at once: it may land before any watch on `deepest` exists.
      const early = join(deepest, 'early.txt');
      await writeFile(early, 'early\n');
      await eventually(() => c.has(early), {
        timeoutMs: 3000,
        message: `round ${String(i)}: no event for ${early}`,
      });
      // `deepest` must be watched for good now: a later write is reported too.
      const late = join(deepest, 'late.txt');
      await writeFile(late, 'late\n');
      await eventually(() => c.has(late), {
        timeoutMs: 3000,
        message: `round ${String(i)}: no event for ${late}`,
      });
      // So is a directory created inside it afterwards.
      const inner = join(deepest, 'inner');
      await mkdir(inner);
      const innerFile = join(inner, 'f.txt');
      await writeFile(innerFile, 'f\n');
      await eventually(() => c.has(innerFile), {
        timeoutMs: 3000,
        message: `round ${String(i)}: no event for ${innerFile}`,
      });
    }
    expect(watcher.backend).toBe(backend);
  });
});

describe('git dir watching on a real repository', () => {
  let env: IsolatedGitEnv;
  let repo: Repo;
  const releases: Release[] = [];
  beforeAll(async () => {
    env = await makeIsolatedGitEnv();
  });
  afterAll(async () => {
    await env.dispose();
  });
  beforeEach(async () => {
    repo = await RepoFixture.in(env)
      .commit('a', { files: { 'README.md': 'hello\n' } })
      .build();
  });
  afterEach(async () => {
    for (const r of releases.splice(0)) r.release();
    await repo.dispose();
  });

  it('reports a .git/index change', async () => {
    const watcher = new NodeFileWatcher(recordingLogger().logger);
    const c = collector();
    const r = await watcher.watchGitDir(repo.gitDir, repo.gitDir, c.cb);
    expect(r.ok).toBe(true);
    if (!r.ok) return;
    releases.push(r.value);
    const index = join(repo.gitDir, 'index');
    let n = 0;
    await eventually(
      async () => {
        if (c.has(index)) return true;
        await repo.writeFile('README.md', `change ${String(n++)}\n`);
        await repo.git(['add', 'README.md']);
        return false;
      },
      { timeoutMs: 5000, intervalMs: 100, message: 'no index event' },
    );
  });

  it('reports new branches, including ones in new subdirectories, and HEAD moves', async () => {
    const watcher = new NodeFileWatcher(recordingLogger().logger);
    const c = collector();
    const r = await watcher.watchGitDir(repo.gitDir, repo.gitDir, c.cb);
    if (!r.ok) throw new Error('watch failed');
    releases.push(r.value);
    await repo.git(['branch', 'topic']);
    await eventually(() => c.all().has(join(repo.gitDir, 'refs', 'heads', 'topic')), {
      message: 'no event for refs/heads/topic',
    });
    await repo.git(['branch', 'feature/deep']);
    await eventually(
      () => [...c.all()].some((p) => p.startsWith(join(repo.gitDir, 'refs', 'heads', 'feature'))),
      {
        message: 'no event for refs/heads/feature',
      },
    );
    // The new directory is watched now, so a second branch inside it is reported by name.
    let i = 0;
    await eventually(
      async () => {
        const name = `feature/next${String(i++)}`;
        await repo.git(['branch', name]);
        await new Promise((res) => setTimeout(res, 100));
        return c.all().has(join(repo.gitDir, 'refs', 'heads', ...name.split('/')));
      },
      { timeoutMs: 5000, intervalMs: 0, message: 'nested branch not reported' },
    );
    await repo.git(['checkout', '-q', 'topic']);
    await eventually(() => c.all().has(join(repo.gitDir, 'HEAD')), { message: 'no HEAD event' });
  });

  it('does not report object writes', async () => {
    const watcher = new NodeFileWatcher(recordingLogger().logger);
    const c = collector();
    const r = await watcher.watchGitDir(repo.gitDir, repo.gitDir, c.cb);
    if (!r.ok) throw new Error('watch failed');
    releases.push(r.value);
    await repo.git(['hash-object', '-w', '--stdin'], { stdin: 'loose object\n' });
    await new Promise((res) => setTimeout(res, 300));
    expect([...c.all()].filter((p) => p.includes(join(repo.gitDir, 'objects')))).toEqual([]);
  });

  it('watches a linked worktree git dir together with the common dir', async () => {
    const wtPath = join(env.home, '..', `wt-${String(Date.now())}`);
    await repo.git(['worktree', 'add', '-q', wtPath, '-b', 'wt-branch']);
    const name = (await repo.git(['rev-parse', '--git-dir'], { cwd: wtPath })).stdout;
    const wtGitDir = new TextDecoder().decode(name).trim();
    const watcher = new NodeFileWatcher(recordingLogger().logger);
    const c = collector();
    const r = await watcher.watchGitDir(wtGitDir, repo.gitDir, c.cb);
    if (!r.ok) throw new Error('watch failed');
    releases.push(r.value);
    await repo.git(['-C', wtPath, 'checkout', '-q', '--detach']);
    await eventually(() => c.all().has(join(wtGitDir, 'HEAD')), {
      message: 'no worktree HEAD event',
    });
    await repo.git(['branch', 'from-main']);
    await eventually(() => c.all().has(join(repo.gitDir, 'refs', 'heads', 'from-main')), {
      message: 'no common-dir ref event',
    });
  });
});
