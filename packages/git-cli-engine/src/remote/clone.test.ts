import { describe, expect, it } from 'vitest';

import {
  controllableStack,
  drain,
  expectErr,
  fakeStack,
  tail,
  unwrap,
} from './__fixtures__/fake-stack.js';
import { cloneKinds, cloneStrategies, isLocalPath, shallowSinceDate } from './clone.js';
import type { CloneOptions } from './types.js';

const URL = 'https://example.com/team/repo.git';

async function cloneArgs(
  opts: CloneOptions,
  url = URL,
): Promise<{ args: string[]; s: ReturnType<typeof fakeStack> }> {
  const s = fakeStack();
  s.fs.seedDir('/dest');
  s.spawner.on(['clone']).exit(0);
  s.spawner.on(['sparse-checkout']).exit(0);
  unwrap(await s.remote.clone(url, '/dest/repo', opts).result);
  return { args: s.argvs()[0] ?? [], s };
}

describe('helpers', () => {
  it('shallowSinceDate renders UTC in git date syntax', () => {
    expect(shallowSinceDate(0)).toBe('1970-01-01 00:00:00 +0000');
    expect(shallowSinceDate(1_700_000_000)).toBe('2023-11-14 22:13:20 +0000');
  });

  it('isLocalPath tells paths from URLs and scp-like addresses', () => {
    for (const p of [
      '/srv/r.git',
      './r',
      '../r',
      '~/r',
      'C:\\r',
      'D:/r',
      'relative/dir',
      'plain',
    ]) {
      expect(isLocalPath(p), p).toBe(true);
    }
    for (const u of ['https://h/r', 'file:///r', 'git@h:r.git', 'h:r', 'ssh://h/r']) {
      expect(isLocalPath(u), u).toBe(false);
    }
  });

  it('cloneKinds combines strategies and implies full', () => {
    expect(cloneKinds({})).toEqual(['full']);
    expect(cloneKinds({ bare: true })).toEqual(['full', 'bare']);
    expect(cloneKinds({ depth: 1, filter: 'blob:none', sparsePaths: ['src'] })).toEqual([
      'shallow',
      'partial',
      'sparse',
    ]);
    expect(cloneKinds({ since: 5 })).toEqual(['shallow']);
    expect(cloneStrategies.map((s) => s.kind)).toEqual(['bare', 'shallow', 'partial', 'sparse']);
  });
});

describe('clone argv per kind', () => {
  it('full clone: progress, positional URL and destination, cwd at the parent', async () => {
    const { args, s } = await cloneArgs({});
    expect(args).toEqual([
      '--literal-pathspecs',
      'clone',
      '--progress',
      '--end-of-options',
      URL,
      '/dest/repo',
    ]);
    expect(s.spawner.calls[0]?.spec.cwd).toBe('/dest');
  });

  it('common options: origin, branch, single-branch, no-tags, no-checkout, submodules', async () => {
    const { args } = await cloneArgs({
      origin: 'upstream',
      branch: 'release/1.0',
      singleBranch: true,
      noTags: true,
      noCheckout: true,
      recurseSubmodules: true,
    });
    expect(args).toEqual([
      '--literal-pathspecs',
      'clone',
      '--origin=upstream',
      '--branch=release/1.0',
      '--single-branch',
      '--no-tags',
      '--no-checkout',
      '--recurse-submodules',
      '--progress',
      '--end-of-options',
      URL,
      '/dest/repo',
    ]);
  });

  it('shallow: depth, since, shallow submodules', async () => {
    const { args } = await cloneArgs({ depth: 1, since: 1_700_000_000, recurseSubmodules: true });
    expect(args).toContain('--depth=1');
    expect(args).toContain('--shallow-since=2023-11-14 22:13:20 +0000');
    expect(args).toContain('--shallow-submodules');
  });

  it('partial: blobless, treeless and blob size limit', async () => {
    expect((await cloneArgs({ filter: 'blob:none' })).args).toContain('--filter=blob:none');
    expect((await cloneArgs({ filter: 'tree:0' })).args).toContain('--filter=tree:0');
    expect((await cloneArgs({ filter: { blobLimitBytes: 1_048_576 } })).args).toContain(
      '--filter=blob:limit=1048576',
    );
  });

  it('shallow or partial clones of local paths add --no-local (else git ignores them)', async () => {
    expect((await cloneArgs({ depth: 1 }, '/srv/r.git')).args).toContain('--no-local');
    expect((await cloneArgs({ filter: 'blob:none' }, '../r.git')).args).toContain('--no-local');
    expect((await cloneArgs({}, '/srv/r.git')).args).not.toContain('--no-local');
    expect((await cloneArgs({ depth: 1 }, 'file:///srv/r.git')).args).not.toContain('--no-local');
  });

  it('sparse: --sparse, then sparse-checkout set --cone with paths on stdin in the new repo', async () => {
    const { args, s } = await cloneArgs({
      sparsePaths: ['/src/', 'docs/ünï'],
      filter: 'blob:none',
    });
    expect(args).toContain('--sparse');
    expect(s.argvs()[1]).toEqual([
      '--literal-pathspecs',
      'sparse-checkout',
      'set',
      '--cone',
      '--stdin',
    ]);
    expect(s.stdinOf(1)).toBe('src\ndocs/ünï\n');
    expect(s.spawner.calls[1]?.spec.cwd).toBe('/dest/repo');
  });

  it('bare clone', async () => {
    const { args } = await cloneArgs({ bare: true });
    expect(args).toContain('--bare');
  });

  it('lfsSkipSmudge sets GIT_LFS_SKIP_SMUDGE=1', async () => {
    const { s } = await cloneArgs({ lfsSkipSmudge: true });
    expect(s.envOf(0)['GIT_LFS_SKIP_SMUDGE']).toBe('1');
  });

  it('returns the destination and the kinds', async () => {
    const s = fakeStack();
    s.fs.seedDir('/dest');
    s.spawner
      .on(['clone'])
      .stderr("Cloning into '/dest/repo'...\nReceiving objects: 100% (3/3), done.\n")
      .exit(0);
    const { result, events } = await drain(s.remote.clone(URL, '/dest/repo', { depth: 2 }));
    expect(unwrap(result)).toEqual({ path: '/dest/repo', kinds: ['shallow'] });
    expect(events.map((e) => e.kind)).toEqual(['message', 'progress']);
  });

  it('uses the nearest existing ancestor as cwd when parents are missing', async () => {
    const s = fakeStack();
    s.fs.seedDir('/base');
    s.spawner.on(['clone']).exit(0);
    unwrap(await s.remote.clone(URL, '/base/a/b/repo').result);
    expect(s.spawner.calls[0]?.spec.cwd).toBe('/base');
  });
});

describe('clone validation and rollback', () => {
  it('refuses invalid options and destinations without spawning', async () => {
    const s = fakeStack();
    s.fs.seed({ '/busy/file.txt': 'x', '/afile': 'x' });
    const bad: [string, string, CloneOptions][] = [
      ['ext::sh -c x', '/d', {}],
      ['https://u:p@h/r.git', '/d', {}],
      [URL, 'relative/dir', {}],
      [URL, '/d\nx', {}],
      [URL, '/d', { depth: 0 }],
      [URL, '/d', { since: -1 }],
      [URL, '/d', { since: 1.5 }],
      [URL, '/d', { filter: 'blob:bogus' as never }],
      [URL, '/d', { filter: { blobLimitBytes: -1 } }],
      [URL, '/d', { sparsePaths: [] }],
      [URL, '/d', { sparsePaths: ['../x'] }],
      [URL, '/d', { sparsePaths: ['src'], noCheckout: true }],
      [URL, '/d', { bare: true, sparsePaths: ['src'] }],
      [URL, '/d', { bare: true, recurseSubmodules: true }],
      [URL, '/d', { origin: 'a b' }],
      [URL, '/d', { branch: '-b' }],
    ];
    for (const [u, d, o] of bad) expectErr(await s.remote.clone(u, d, o).result, 'InvalidArgument');
    const busy = expectErr(await s.remote.clone(URL, '/busy').result, 'PreconditionFailed');
    expect(busy.details['reason']).toBe('alreadyExists');
    expectErr(await s.remote.clone(URL, '/afile').result, 'PreconditionFailed');
    expect(s.spawner.calls).toHaveLength(0);
  });

  it('sparse needs cone support (Unsupported on old git)', async () => {
    const s = fakeStack({ version: '2.24.0' });
    expectErr(await s.remote.clone(URL, '/d', { sparsePaths: ['src'] }).result, 'Unsupported');
  });

  it('a failed clone removes the destination it created', async () => {
    const s = controllableStack();
    s.fs.seedDir('/dest');
    const op = s.remote.clone(URL, '/dest/repo');
    const proc = await s.spawner.next();
    s.fs.seed({ '/dest/repo/.git/HEAD': 'ref: refs/heads/main\n' });
    proc.emitStderr("fatal: Authentication failed for 'https://example.com/team/repo.git/'\n");
    proc.exit(128);
    expectErr(await op.result, 'AuthFailed');
    expect(await s.fs.exists('/dest/repo')).toBe(false);
    expect(await s.fs.exists('/dest')).toBe(true);
  });

  it('a killed clone into an existing empty directory empties it but keeps it', async () => {
    const s = controllableStack();
    s.fs.seedDir('/dest/repo');
    const op = s.remote.clone(URL, '/dest/repo');
    const proc = await s.spawner.next();
    expect(tail(proc.spec.args)).toContain('clone');
    s.fs.seed({ '/dest/repo/.git/objects/pack/tmp_pack_1': 'x', '/dest/repo/README': 'x' });
    op.cancel();
    expect(await proc.killed).toBe('tree');
    expectErr(await op.result, 'Cancelled');
    expect(await s.fs.exists('/dest/repo')).toBe(true);
    const left = await s.fs.readDir('/dest/repo');
    expect(left.ok && left.value).toEqual([]);
  });

  it('a failing sparse step rolls the clone back', async () => {
    const s = controllableStack();
    s.fs.seedDir('/dest');
    const op = s.remote.clone(URL, '/dest/repo', { sparsePaths: ['src'] });
    const cloneProc = await s.spawner.next();
    s.fs.seed({ '/dest/repo/.git/HEAD': 'x' });
    cloneProc.exit(0);
    const sparse = await s.spawner.next();
    expect(tail(sparse.spec.args)).toContain('sparse-checkout');
    sparse.emitStderr('fatal: bad\n');
    sparse.exit(128);
    expectErr(await op.result, 'GitFailed');
    expect(await s.fs.exists('/dest/repo')).toBe(false);
  });

  it('never removes a destination that something else filled after the check', async () => {
    const s = controllableStack();
    s.fs.seedDir('/dest');
    const op = s.remote.clone(URL, '/dest/repo');
    const proc = await s.spawner.next();
    // A concurrent writer created the directory between our check and git's own.
    s.fs.seed({ '/dest/repo/precious.txt': 'theirs' });
    proc.emitStderr(
      "fatal: destination path '/dest/repo' already exists and is not an empty directory.\n",
    );
    proc.exit(128);
    expect((await op.result).ok).toBe(false);
    expect(await s.fs.exists('/dest/repo/precious.txt')).toBe(true);
  });

  it('a cleanup failure is logged, the original error returned', async () => {
    const s = fakeStack();
    s.fs.seedDir('/dest');
    s.spawner
      .on(['clone'])
      .stderr('fatal: unable to access x: Could not resolve host: h\n')
      .exit(128);
    s.fs.failNext('remove', 'Io');
    expectErr(await s.remote.clone(URL, '/dest/repo').result, 'Io');
    expect(s.logger.records.some((r) => r.msg === 'remote.clone.cleanupFailed')).toBe(true);
  });

  it('a stat failure on the destination is returned', async () => {
    const s = fakeStack();
    s.fs.failNext('stat', 'Io');
    expectErr(await s.remote.clone(URL, '/dest/repo').result, 'Io');
    const s2 = fakeStack();
    s2.fs.seedDir('/dest/repo');
    s2.fs.failNext('readDir', 'Io');
    expectErr(await s2.remote.clone(URL, '/dest/repo').result, 'Io');
  });

  it('Windows destinations', async () => {
    const s = fakeStack({ platform: 'win32' });
    s.fs.seedDir('C:\\dest');
    s.spawner.on(['clone']).exit(0);
    expect(unwrap(await s.remote.clone(URL, 'C:\\dest\\repo').result).path).toBe('C:\\dest\\repo');
    expect(s.spawner.calls[0]?.spec.cwd).toBe('C:\\dest');
    expectErr(await s.remote.clone(URL, '/posix/abs').result, 'InvalidArgument');
  });
});
