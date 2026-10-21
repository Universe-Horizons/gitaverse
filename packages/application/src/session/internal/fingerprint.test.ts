import { describe, expect, it } from 'vitest';

import { unsafeRefName } from '@git-averse/domain';
import { InMemoryFileSystem } from '@git-averse/testing';

import { makeInfo } from '../__fixtures__/harness.js';

import {
  baseFiles,
  fingerprintPaths,
  hashBytes,
  indexPath,
  isKnown,
  maxRememberedEntries,
  readHeadTarget,
  refPath,
  remember,
} from './fingerprint.js';
import { isWindowsPath, normalisePath, pathKey, relativeTo } from './paths.js';

const info = makeInfo({ root: '/wt/a', gitDir: '/repo/.git/worktrees/a', commonDir: '/repo/.git' });

describe('fingerprint', () => {
  it('lists the base files with their areas', () => {
    const files = baseFiles(info, unsafeRefName('refs/heads/a'), [
      unsafeRefName('refs/heads/a'),
      unsafeRefName('refs/stash'),
    ]);
    expect(files).toEqual([
      { path: '/repo/.git/worktrees/a/HEAD', areas: ['head'] },
      { path: '/repo/.git/worktrees/a/index', areas: ['index'] },
      { path: '/repo/.git/packed-refs', areas: ['refs'] },
      { path: '/repo/.git/reftable/tables.list', areas: ['refs'] },
      { path: '/repo/.git/refs/heads/a', areas: ['refs', 'head'] },
      { path: '/repo/.git/refs/stash', areas: ['stash', 'refs'] },
    ]);
    expect(indexPath(info)).toBe('/repo/.git/worktrees/a/index');
  });

  it('places per-worktree refs in the git dir', () => {
    expect(refPath(info, unsafeRefName('refs/bisect/bad'))).toBe(
      '/repo/.git/worktrees/a/refs/bisect/bad',
    );
    expect(refPath(info, unsafeRefName('refs/worktree/x'))).toBe(
      '/repo/.git/worktrees/a/refs/worktree/x',
    );
    expect(refPath(info, unsafeRefName('refs/heads/x'))).toBe('/repo/.git/refs/heads/x');
  });

  it('observes content, stat, directories and missing files', async () => {
    const fs = new InMemoryFileSystem();
    fs.seed({ '/r/small': 'abc', '/r/big': 'x'.repeat(5000) });
    fs.seedDir('/r/dir');
    const fp = await fingerprintPaths(fs, [
      '/r/small',
      '/r/big',
      '/r/dir',
      '/r/missing',
      '/r/small',
    ]);
    expect(fp?.get('/r/small')).toBe(`c:${hashBytes(new TextEncoder().encode('abc'))}`);
    expect(fp?.get('/r/big')).toMatch(/^s:\d+:5000$/);
    expect(fp?.get('/r/dir')).toMatch(/^d:/);
    expect(fp?.get('/r/missing')).toBe('-');
    expect(fp?.size).toBe(4);
  });

  it('an I/O error makes the fingerprint unknown', async () => {
    const fs = new InMemoryFileSystem();
    fs.seed({ '/r/a': 'a' });
    fs.failNext('stat', 'Io');
    expect(await fingerprintPaths(fs, ['/r/a'])).toBeUndefined();
    fs.failNext('readFile', 'Io');
    expect(await fingerprintPaths(fs, ['/r/a'])).toBeUndefined();
    fs.failNext('readFile', 'NotFound');
    expect((await fingerprintPaths(fs, ['/r/a']))?.get('/r/a')).toBe('-');
    fs.failNext('stat', 'NotFound');
    expect((await fingerprintPaths(fs, ['/r/a']))?.get('/r/a')).toBe('-');
  });

  it('remembers and compares', () => {
    const remembered = new Map<string, string>();
    remember(remembered, new Map([['a', '1']]));
    expect(isKnown(new Map([['a', '1']]), remembered)).toBe(true);
    expect(isKnown(new Map([['a', '2']]), remembered)).toBe(false);
    expect(isKnown(new Map([['b', '1']]), remembered)).toBe(false);
    const many = new Map(
      Array.from({ length: maxRememberedEntries }, (_, i) => [`k${String(i)}`, 'v']),
    );
    remember(remembered, many);
    expect(remembered.has('a')).toBe(false);
    expect(remembered.size).toBe(maxRememberedEntries);
  });

  it('hashes content and length', () => {
    expect(hashBytes(new Uint8Array([1, 2]))).not.toBe(hashBytes(new Uint8Array([2, 1])));
    expect(hashBytes(new Uint8Array())).toMatch(/:0$/);
  });

  it('reads HEAD targets', async () => {
    const fs = new InMemoryFileSystem();
    const main = makeInfo();
    expect(await readHeadTarget(fs, main)).toBeUndefined();
    fs.seed({ '/repo/.git/HEAD': 'ref: refs/heads/main\n' });
    expect(await readHeadTarget(fs, main)).toBe('refs/heads/main');
    // Branch names are UTF-8; the name must equal what the watcher's path decodes to.
    fs.seed({ '/repo/.git/HEAD': 'ref: refs/heads/feature/ünï-✓\r\n' });
    expect(await readHeadTarget(fs, main)).toBe('refs/heads/feature/ünï-✓');
    fs.seed({ '/repo/.git/HEAD': new Uint8Array([0x72, 0x65, 0x66, 0x3a, 0x20, 0xff, 0x0a]) });
    expect(await readHeadTarget(fs, main)).toBeNull();
    fs.seed({ '/repo/.git/HEAD': 'ref: refs/heads/.invalid\n' });
    expect(await readHeadTarget(fs, main)).toBeNull();
    fs.seed({ '/repo/.git/HEAD': `${'a'.repeat(40)}\n` });
    expect(await readHeadTarget(fs, main)).toBeNull();
  });
});

describe('paths', () => {
  it('normalises POSIX and Windows paths', () => {
    expect(normalisePath('/a//b/')).toEqual({ text: '/a/b', key: '/a/b' });
    expect(normalisePath('/')).toEqual({ text: '/', key: '/' });
    expect(normalisePath('C:\\Repo\\X\\')).toEqual({ text: 'C:/Repo/X', key: 'c:/repo/x' });
    expect(normalisePath('\\\\Srv\\Share\\r')).toEqual({
      text: '//Srv/Share/r',
      key: '//srv/share/r',
    });
    expect(pathKey('/A/b')).toBe('/A/b');
    expect(isWindowsPath('C:/x')).toBe(true);
    expect(isWindowsPath('/x')).toBe(false);
  });

  it('relativeTo handles a root ending in a separator', () => {
    expect(relativeTo('/', normalisePath('/a/b'))).toBe('a/b');
    expect(relativeTo('/r', normalisePath('/r'))).toBe('');
    expect(relativeTo('/r', normalisePath('/rx'))).toBeUndefined();
  });
});
