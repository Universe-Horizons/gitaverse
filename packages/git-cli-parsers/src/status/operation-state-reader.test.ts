import { describe, expect, it } from 'vitest';

import { unsafeRepoId, unsafeRepoPath, type RepositoryInfo } from '@git-averse/domain';
import { AppError, err, ok, type AsyncResult, type CallOptions } from '@git-averse/kernel';

import { OID_A, OID_B, OID_C } from '../__fixtures__/bytes.js';

import { OperationStateReader, type OperationStateFileSystem } from './operation-state-reader.js';

/** A minimal in-memory file system: files map to text, directories to `null`. */
class FakeFs implements OperationStateFileSystem {
  readonly entries = new Map<string, string | null>();
  readonly calls: string[] = [];
  failOn: { path: string; error: AppError } | undefined;
  onCall: (() => void) | undefined;

  constructor(readonly root: string) {}

  file(rel: string, text: string): this {
    this.entries.set(`${this.root}/${rel}`, text);
    return this;
  }

  dir(rel: string): this {
    this.entries.set(`${this.root}/${rel}`, null);
    return this;
  }

  #fail(path: string): AppError | undefined {
    this.calls.push(path);
    this.onCall?.();
    return this.failOn?.path === path ? this.failOn.error : undefined;
  }

  readText(path: string): AsyncResult<string> {
    const failure = this.#fail(path);
    if (failure !== undefined) return Promise.resolve(err(failure));
    const v = this.entries.get(path);
    if (typeof v === 'string') return Promise.resolve(ok(v));
    return Promise.resolve(
      err(
        AppError.create({
          code: 'NotFound',
          message: { key: 'test.notFound', fallback: 'not found' },
          details: { path },
        }),
      ),
    );
  }

  stat(path: string): AsyncResult<{ readonly kind: string } | null> {
    const failure = this.#fail(path);
    if (failure !== undefined) return Promise.resolve(err(failure));
    if (!this.entries.has(path)) return Promise.resolve(ok(null));
    return Promise.resolve(ok({ kind: this.entries.get(path) === null ? 'directory' : 'file' }));
  }
}

const GIT_DIR = '/repo/.git';
const repo: RepositoryInfo = {
  id: unsafeRepoId('repo'),
  worktree: unsafeRepoPath('/repo'),
  gitDir: unsafeRepoPath(GIT_DIR),
  commonDir: unsafeRepoPath(GIT_DIR),
  isBare: false,
  isShallow: false,
  objectFormat: 'sha1',
};

const io = AppError.create({
  code: 'Io',
  message: { key: 'test.io', fallback: 'io' },
  details: {},
});

async function read(fs: FakeFs, o?: CallOptions) {
  return new OperationStateReader(fs).read(repo, o);
}

describe('OperationStateReader', () => {
  it('reports none when no state file exists', async () => {
    expect(await read(new FakeFs(GIT_DIR))).toEqual(ok({ kind: 'none' }));
  });

  it('reads a merge with one or several heads', async () => {
    expect(await read(new FakeFs(GIT_DIR).file('MERGE_HEAD', `${OID_A}\n`))).toEqual(
      ok({ kind: 'merge', heads: [OID_A] }),
    );
    expect(
      await read(new FakeFs(GIT_DIR).file('MERGE_HEAD', `${OID_A}\n${OID_B}\r\n\n${OID_C}\n`)),
    ).toEqual(ok({ kind: 'merge', heads: [OID_A, OID_B, OID_C] }));
  });

  it('reads an interactive rebase with progress (rebase-merge)', async () => {
    const fs = new FakeFs(GIT_DIR)
      .dir('rebase-merge')
      .file('rebase-merge/interactive', '')
      .file('rebase-merge/onto', `${OID_A}\n`)
      .file('rebase-merge/head-name', 'refs/heads/feature\n')
      .file('rebase-merge/msgnum', '2\n')
      .file('rebase-merge/end', '5\n');
    expect(await read(fs)).toEqual(
      ok({
        kind: 'rebase',
        interactive: true,
        onto: OID_A,
        headName: 'refs/heads/feature',
        current: 2,
        total: 5,
      }),
    );
  });

  it('reads a non-interactive merge-backend rebase without optional files', async () => {
    expect(await read(new FakeFs(GIT_DIR).dir('rebase-merge'))).toEqual(
      ok({ kind: 'rebase', interactive: false }),
    );
  });

  it('omits headName for a detached rebase', async () => {
    const fs = new FakeFs(GIT_DIR)
      .dir('rebase-merge')
      .file('rebase-merge/head-name', 'detached HEAD\n');
    expect(await read(fs)).toEqual(ok({ kind: 'rebase', interactive: false }));
    const empty = new FakeFs(GIT_DIR).dir('rebase-apply').file('rebase-apply/head-name', '\n');
    expect(await read(empty)).toEqual(ok({ kind: 'rebase', interactive: false }));
  });

  it('reads an apply-backend rebase or am (rebase-apply)', async () => {
    const fs = new FakeFs(GIT_DIR)
      .dir('rebase-apply')
      .file('rebase-apply/onto', OID_B)
      .file('rebase-apply/head-name', 'refs/heads/topic')
      .file('rebase-apply/next', '1')
      .file('rebase-apply/last', '3');
    expect(await read(fs)).toEqual(
      ok({
        kind: 'rebase',
        interactive: false,
        onto: OID_B,
        headName: 'refs/heads/topic',
        current: 1,
        total: 3,
      }),
    );
  });

  it('reads cherry-pick, revert and bisect', async () => {
    expect(await read(new FakeFs(GIT_DIR).file('CHERRY_PICK_HEAD', `${OID_A}\n`))).toEqual(
      ok({ kind: 'cherryPick', head: OID_A }),
    );
    expect(await read(new FakeFs(GIT_DIR).file('REVERT_HEAD', `${OID_B}\n`))).toEqual(
      ok({ kind: 'revert', head: OID_B }),
    );
    expect(await read(new FakeFs(GIT_DIR).file('BISECT_START', 'main\n'))).toEqual(
      ok({ kind: 'bisect' }),
    );
  });

  it('applies the precedence rebase > merge > cherry-pick > revert > bisect', async () => {
    const all = new FakeFs(GIT_DIR)
      .file('MERGE_HEAD', OID_A)
      .file('CHERRY_PICK_HEAD', OID_B)
      .file('REVERT_HEAD', OID_C)
      .file('BISECT_START', 'x');
    expect(await read(all)).toEqual(ok({ kind: 'merge', heads: [OID_A] }));
    all.dir('rebase-apply');
    expect(await read(all)).toEqual(ok({ kind: 'rebase', interactive: false }));
    all.dir('rebase-merge');
    expect(await read(all)).toEqual(ok({ kind: 'rebase', interactive: false }));
    const noMerge = new FakeFs(GIT_DIR).file('CHERRY_PICK_HEAD', OID_B).file('REVERT_HEAD', OID_C);
    expect(await read(noMerge)).toEqual(ok({ kind: 'cherryPick', head: OID_B }));
  });

  it('uses the per-worktree git directory with the native separator', async () => {
    const winRepo: RepositoryInfo = {
      ...repo,
      gitDir: unsafeRepoPath('C:\\repo\\.git\\worktrees\\wt'),
    };
    const fs = new FakeFs('C:\\repo\\.git\\worktrees\\wt');
    fs.entries.set('C:\\repo\\.git\\worktrees\\wt\\MERGE_HEAD', OID_A);
    expect(await new OperationStateReader(fs).read(winRepo)).toEqual(
      ok({ kind: 'merge', heads: [OID_A] }),
    );
    expect(fs.calls).toContain('C:\\repo\\.git\\worktrees\\wt\\rebase-merge');
  });

  it.each([
    ['MERGE_HEAD', 'not-an-oid'],
    ['CHERRY_PICK_HEAD', 'zz'],
    ['REVERT_HEAD', ''],
  ])('rejects malformed %s', async (file, text) => {
    const r = await read(new FakeFs(GIT_DIR).file(file, text));
    expect(!r.ok && r.error.code).toBe('ParseError');
  });

  it.each([
    ['rebase-merge/onto', 'zz'],
    ['rebase-merge/head-name', 'bad..name'],
    ['rebase-merge/msgnum', 'two'],
    ['rebase-merge/end', '-1'],
  ])('rejects a malformed %s', async (file, text) => {
    const r = await read(new FakeFs(GIT_DIR).dir('rebase-merge').file(file, text));
    expect(!r.ok && r.error.code).toBe('ParseError');
  });

  it.each([
    'rebase-merge',
    'rebase-merge/interactive',
    'rebase-merge/onto',
    'rebase-merge/head-name',
    'rebase-merge/msgnum',
    'rebase-merge/end',
    'rebase-apply',
    'MERGE_HEAD',
    'CHERRY_PICK_HEAD',
    'REVERT_HEAD',
    'BISECT_START',
  ])('propagates a file system error on %s', async (file) => {
    const fs = new FakeFs(GIT_DIR).dir('rebase-merge');
    if (!file.startsWith('rebase-merge')) fs.entries.clear();
    fs.failOn = { path: `${GIT_DIR}/${file}`, error: io };
    const r = await read(fs);
    expect(r).toEqual(err(io));
  });

  it('treats NotFound from stat as absent', async () => {
    const fs = new FakeFs(GIT_DIR);
    fs.failOn = {
      path: `${GIT_DIR}/rebase-merge`,
      error: AppError.create({
        code: 'NotFound',
        message: { key: 'k', fallback: 'f' },
        details: {},
      }),
    };
    expect(await read(fs)).toEqual(ok({ kind: 'none' }));
  });

  it('returns Cancelled when the signal is already aborted and touches no file', async () => {
    const fs = new FakeFs(GIT_DIR);
    const r = await read(fs, { signal: AbortSignal.abort() });
    expect(!r.ok && r.error.code).toBe('Cancelled');
    expect(fs.calls).toEqual([]);
  });

  it('stops at the next file access when aborted mid-way', async () => {
    const fs = new FakeFs(GIT_DIR).file('MERGE_HEAD', OID_A);
    const controller = new AbortController();
    fs.onCall = () => {
      if (fs.calls.length === 2) controller.abort();
    };
    const r = await read(fs, { signal: controller.signal });
    expect(!r.ok && r.error.code).toBe('Cancelled');
    expect(fs.calls).toHaveLength(2);
  });
});
