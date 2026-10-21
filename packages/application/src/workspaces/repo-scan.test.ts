import { describe, expect, it } from 'vitest';

import { InMemoryFileSystem } from '@git-averse/testing';

import { errorCode, seedRepos, value } from './__fixtures__/fakes.js';
import { detectRepository, findRepositoryRoot, scanForRepositories } from './repo-scan.js';

describe('detectRepository', () => {
  it('detects work trees (dir or file .git), bare repos and plain folders', async () => {
    const fs = new InMemoryFileSystem();
    seedRepos(fs, '/r/a');
    fs.seed({
      '/r/b/.git': 'gitdir: /x\n',
      '/r/bare/HEAD': 'ref\n',
      '/r/bare/objects/x': '',
      '/r/bare/refs/x': '',
      '/r/plain/f': '',
      '/r/file': 'x',
    });
    expect(value(await detectRepository(fs, '/r/a'))).toBe('worktree');
    expect(value(await detectRepository(fs, '/r/b'))).toBe('worktree');
    expect(value(await detectRepository(fs, '/r/bare'))).toBe('bare');
    expect(value(await detectRepository(fs, '/r/plain'))).toBeNull();
    expect(value(await detectRepository(fs, '/r/file'))).toBeNull();
    expect(value(await detectRepository(fs, '/r/none'))).toBeNull();
  });
  it('propagates file-system errors', async () => {
    const fs = new InMemoryFileSystem();
    fs.seedDir('/r');
    fs.failNext('stat', { code: 'Io', message: 'x' } as never);
    expect(errorCode(await detectRepository(fs, '/r'))).toBe('Io');
  });
});

describe('findRepositoryRoot', () => {
  it('walks up from a sub-folder', async () => {
    const fs = new InMemoryFileSystem();
    seedRepos(fs, '/r/a');
    fs.seedDir('/r/a/packages/x');
    expect(value(await findRepositoryRoot(fs, '/r/a/packages/x')).path).toBe('/r/a');
    expect(value(await findRepositoryRoot(fs, '/r/a')).path).toBe('/r/a');
  });
  it('reports missing folders and non-repositories', async () => {
    const fs = new InMemoryFileSystem();
    fs.seedDir('/r/p');
    expect(errorCode(await findRepositoryRoot(fs, '/r/gone'))).toBe('NotFound');
    expect(errorCode(await findRepositoryRoot(fs, '/r/p'))).toBe('NotARepository');
  });
});

describe('scanForRepositories', () => {
  function tree(): InMemoryFileSystem {
    const fs = new InMemoryFileSystem();
    seedRepos(fs, '/root/b', '/root/a', '/root/g/h/deep', '/root/g/c');
    fs.seed({
      '/root/b/sub/.git/HEAD': '',
      '/root/node_modules/x/.git/HEAD': '',
      '/root/.hidden/r/.git/HEAD': '',
    });
    fs.seed({
      '/root/bare.git/HEAD': 'r',
      '/root/bare.git/objects/o': '',
      '/root/bare.git/refs/r': '',
    });
    fs.seedDir('/root/empty');
    return fs;
  }
  it('finds repositories breadth-first in name order, not descending into repos', async () => {
    const r = value(await scanForRepositories(tree(), '/root'));
    expect(r.repos.map((x) => x.path)).toEqual([
      '/root/a',
      '/root/b',
      '/root/bare.git',
      '/root/g/c',
      '/root/g/h/deep',
    ]);
    expect(r.repos.find((x) => x.path === '/root/bare.git')?.kind).toBe('bare');
    expect(r.truncated).toBe(false);
  });
  it('honours depth, hidden and the repository limit', async () => {
    expect(
      value(await scanForRepositories(tree(), '/root', { maxDepth: 1 })).repos.map((x) => x.path),
    ).toEqual(['/root/a', '/root/b', '/root/bare.git']);
    expect(
      value(await scanForRepositories(tree(), '/root', { includeHidden: true })).repos.map(
        (x) => x.path,
      ),
    ).toContain('/root/.hidden/r');
    const lim = value(await scanForRepositories(tree(), '/root', { maxRepos: 2 }));
    expect(lim.repos).toHaveLength(2);
    expect(lim.truncated).toBe(true);
    // Directory budget: the root plus `a` and `b` are read, then the scan stops.
    const dirs = value(await scanForRepositories(tree(), '/root', { maxDirectories: 3 }));
    expect(dirs.repos.map((x) => x.path)).toEqual(['/root/a', '/root/b']);
    expect(dirs.truncated).toBe(true);
  });
  it('treats the root itself as a repository', async () => {
    const fs = new InMemoryFileSystem();
    seedRepos(fs, '/solo');
    expect(value(await scanForRepositories(fs, '/solo')).repos.map((x) => x.path)).toEqual([
      '/solo',
    ]);
  });
  it('lists symlinks to repositories but never follows other links', async () => {
    const fs = tree();
    fs.symlink('/root/link', '/root/a');
    fs.symlink('/root/loop', '/root');
    const r = value(await scanForRepositories(fs, '/root'));
    expect(r.repos.map((x) => x.path)).toContain('/root/link');
    expect(r.repos.map((x) => x.path)).not.toContain('/root/loop');
  });
  it('rejects bad input', async () => {
    const fs = tree();
    expect(errorCode(await scanForRepositories(fs, '/nope'))).toBe('NotFound');
    expect(errorCode(await scanForRepositories(fs, '/root/a/.git/HEAD'))).toBe('InvalidArgument');
    expect(errorCode(await scanForRepositories(fs, '/root', { maxDepth: -1 }))).toBe(
      'InvalidArgument',
    );
    expect(errorCode(await scanForRepositories(fs, '/root', { maxRepos: 0 }))).toBe(
      'InvalidArgument',
    );
    expect(errorCode(await scanForRepositories(fs, '/root', { maxDirectories: 0 }))).toBe(
      'InvalidArgument',
    );
  });
  it('counts unreadable directories and aborts on cancel', async () => {
    const fs = tree();
    fs.failNext('readDir', { code: 'Io', message: 'x' } as never); // root fails: error
    expect(errorCode(await scanForRepositories(fs, '/root'))).toBe('Io');
    const c = new AbortController();
    c.abort();
    expect(errorCode(await scanForRepositories(tree(), '/root', { signal: c.signal }))).toBe(
      'Cancelled',
    );
  });
  it('handles a wide tree', async () => {
    const fs = new InMemoryFileSystem();
    for (let i = 0; i < 300; i++) seedRepos(fs, `/w/r${String(i).padStart(3, '0')}`);
    const r = value(await scanForRepositories(fs, '/w'));
    expect(r.repos).toHaveLength(300);
    expect(r.repos[0]?.path).toBe('/w/r000');
  });
});
