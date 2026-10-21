import { describe, expect, it } from 'vitest';

import { AppError } from '@git-averse/kernel';

import { errCode, unwrapOk } from '../__fixtures__/helpers.js';
import { FakeClock } from '../clock/fake-clock.js';
import { utf8 } from '../internal/bytes.js';

import { InMemoryFileSystem } from './in-memory-file-system.js';

const text = (b: Uint8Array): string => new TextDecoder().decode(b);

describe('InMemoryFileSystem (POSIX)', () => {
  it('seeds files with parent directories and reads them back', async () => {
    const fs = new InMemoryFileSystem();
    fs.seed({ '/repo/a/b.txt': 'hello', '/repo/bin': new Uint8Array([0, 255]) });
    expect(text(unwrapOk(await fs.readFile('/repo/a/b.txt')))).toBe('hello');
    expect(unwrapOk(await fs.readFile('/repo/bin'))).toEqual(new Uint8Array([0, 255]));
    expect(unwrapOk(await fs.stat('/repo/a'))?.kind).toBe('directory');
    expect(fs.writes).toEqual([]);
    expect(fs.list().map((e) => `${e.kind}:${e.path}`)).toEqual([
      'directory:/repo',
      'directory:/repo/a',
      'file:/repo/a/b.txt',
      'file:/repo/bin',
    ]);
  });

  it('seed rejects relative paths and files used as directories', () => {
    const fs = new InMemoryFileSystem();
    expect(() => {
      fs.seed({ 'rel/x': '' });
    }).toThrow(RangeError);
    fs.seed({ '/f': '' });
    expect(() => {
      fs.seed({ '/f/x': '' });
    }).toThrow(/not a directory/);
  });

  it('readFile returns a copy', async () => {
    const fs = new InMemoryFileSystem();
    fs.seed({ '/x': 'abc' });
    const a = unwrapOk(await fs.readFile('/x'));
    a[0] = 0;
    expect(fs.peekText('/x')).toBe('abc');
  });

  it('readText strips a BOM and replaces invalid UTF-8', async () => {
    const fs = new InMemoryFileSystem();
    fs.seed({
      '/bom': new Uint8Array([0xef, 0xbb, 0xbf, 0x68, 0x69]),
      '/bad': new Uint8Array([0x61, 0xff, 0x62]),
    });
    expect(unwrapOk(await fs.readText('/bom'))).toBe('hi');
    expect(unwrapOk(await fs.readText('/bad'))).toBe('a\uFFFDb');
  });

  it('reports NotFound, directories as Io and relative paths as InvalidArgument', async () => {
    const fs = new InMemoryFileSystem();
    fs.seedDir('/d');
    expect(errCode(await fs.readFile('/missing'))).toBe('NotFound');
    expect(errCode(await fs.readFile('/missing/deeper'))).toBe('NotFound');
    expect(errCode(await fs.readFile('/d'))).toBe('Io');
    expect(errCode(await fs.readFile('/'))).toBe('Io');
    expect(errCode(await fs.readFile('relative'))).toBe('InvalidArgument');
    expect(errCode(await fs.readFile('/a\0b'))).toBe('InvalidArgument');
  });

  it('normalises . and .. and duplicate separators', async () => {
    const fs = new InMemoryFileSystem();
    fs.seed({ '/a/b/c.txt': 'x' });
    expect(unwrapOk(await fs.readText('/a/./b/../b//c.txt'))).toBe('x');
    expect(unwrapOk(await fs.readText('/../a/b/c.txt'))).toBe('x');
  });

  describe('writeFileAtomic', () => {
    it('creates and replaces files, records writes and keeps the mode', async () => {
      const fs = new InMemoryFileSystem();
      fs.seed({ '/r/x.sh': 'old' });
      fs.chmod('/r/x.sh', 0o755);
      unwrapOk(await fs.writeFileAtomic('/r/x.sh', 'new'));
      unwrapOk(await fs.writeFileAtomic('/r/y.txt', utf8('ünï')));
      expect(fs.peekText('/r/x.sh')).toBe('new');
      expect(unwrapOk(await fs.stat('/r/x.sh'))?.mode).toBe(0o755);
      expect(unwrapOk(await fs.stat('/r/y.txt'))?.mode).toBe(0o644);
      expect(fs.peekText('/r/y.txt')).toBe('ünï');
      expect(fs.writes).toEqual(['/r/x.sh', '/r/y.txt']);
    });

    it('needs an existing parent and leaves nothing behind on failure', async () => {
      const fs = new InMemoryFileSystem();
      expect(errCode(await fs.writeFileAtomic('/no/parent.txt', 'x'))).toBe('NotFound');
      expect(fs.list()).toEqual([]);
      fs.seed({ '/file': 'f' });
      expect(errCode(await fs.writeFileAtomic('/file/child', 'x'))).toBe('Io');
      expect(fs.writes).toEqual([]);
    });

    it('refuses to replace a directory or a root', async () => {
      const fs = new InMemoryFileSystem();
      fs.seedDir('/d');
      expect(errCode(await fs.writeFileAtomic('/d', 'x'))).toBe('Io');
      expect(errCode(await fs.writeFileAtomic('/', 'x'))).toBe('Io');
      expect(unwrapOk(await fs.stat('/d'))?.kind).toBe('directory');
    });

    it('is all-or-nothing under an injected failure', async () => {
      const fs = new InMemoryFileSystem();
      fs.seed({ '/cfg.json': '{"v":1}' });
      fs.failNext('writeFileAtomic', 'Io');
      expect(errCode(await fs.writeFileAtomic('/cfg.json', '{"v":2}'))).toBe('Io');
      expect(fs.peekText('/cfg.json')).toBe('{"v":1}');
      expect(fs.writes).toEqual([]);
      unwrapOk(await fs.writeFileAtomic('/cfg.json', '{"v":2}'));
      expect(fs.peekText('/cfg.json')).toBe('{"v":2}');
    });

    it('stores a copy of the given bytes', async () => {
      const fs = new InMemoryFileSystem();
      const data = utf8('abc');
      unwrapOk(await fs.writeFileAtomic('/x', data));
      data[0] = 0x7a;
      expect(fs.peekText('/x')).toBe('abc');
    });

    it('writes through a symbolic link to its target', async () => {
      const fs = new InMemoryFileSystem();
      fs.seed({ '/real/target.txt': 'old' });
      fs.symlink('/link.txt', '/real/target.txt');
      unwrapOk(await fs.writeFileAtomic('/link.txt', 'new'));
      expect(fs.peekText('/real/target.txt')).toBe('new');
    });
  });

  describe('failNext', () => {
    it('queues failures per operation, in order', async () => {
      const fs = new InMemoryFileSystem();
      fs.seed({ '/x': '1' });
      const custom = AppError.create({ code: 'Io', message: { key: 'k', fallback: 'EBUSY' } });
      fs.failNext('readFile', custom);
      fs.failNext('readFile', 'NotFound');
      const first = await fs.readFile('/x');
      expect(first.ok ? undefined : first.error).toBe(custom);
      expect(errCode(await fs.readFile('/x'))).toBe('NotFound');
      expect(unwrapOk(await fs.readFile('/x'))).toEqual(utf8('1'));
      // Other operations are unaffected.
      fs.failNext('stat', 'Io');
      expect(unwrapOk(await fs.readText('/x'))).toBe('1');
      expect(errCode(await fs.stat('/x'))).toBe('Io');
    });

    it('exists reads an injected failure as false', async () => {
      const fs = new InMemoryFileSystem();
      fs.seed({ '/x': '' });
      fs.failNext('exists', 'Io');
      expect(await fs.exists('/x')).toBe(false);
      expect(await fs.exists('/x')).toBe(true);
    });

    it('covers every operation', async () => {
      const fs = new InMemoryFileSystem();
      fs.seed({ '/a/x': '' });
      for (const op of ['readText', 'readDir', 'mkdirp', 'remove', 'realpath', 'rename'] as const) {
        fs.failNext(op, 'Io');
      }
      expect(errCode(await fs.readText('/a/x'))).toBe('Io');
      expect(errCode(await fs.readDir('/a'))).toBe('Io');
      expect(errCode(await fs.mkdirp('/b'))).toBe('Io');
      expect(errCode(await fs.remove('/a', { recursive: true }))).toBe('Io');
      expect(errCode(await fs.realpath('/a'))).toBe('Io');
      expect(errCode(await fs.rename('/a/x', '/a/y'))).toBe('Io');
      expect(fs.peekText('/a/x')).toBe('');
    });
  });

  it('every operation honours an aborted signal', async () => {
    const fs = new InMemoryFileSystem();
    fs.seed({ '/x': '' });
    const ac = new AbortController();
    ac.abort();
    const o = { signal: ac.signal };
    expect(errCode(await fs.readFile('/x', o))).toBe('Cancelled');
    expect(errCode(await fs.writeFileAtomic('/x', 'y', o))).toBe('Cancelled');
    expect(errCode(await fs.stat('/x', o))).toBe('Cancelled');
    expect(errCode(await fs.readDir('/', o))).toBe('Cancelled');
    expect(errCode(await fs.mkdirp('/d', o))).toBe('Cancelled');
    expect(errCode(await fs.remove('/x', { recursive: false }, o))).toBe('Cancelled');
    expect(errCode(await fs.realpath('/x', o))).toBe('Cancelled');
    expect(errCode(await fs.rename('/x', '/y', o))).toBe('Cancelled');
    expect(await fs.exists('/x', o)).toBe(false);
    expect(fs.peekText('/x')).toBe('');
  });

  it('stat reports kind, size, mode and mtime; null when missing', async () => {
    const clock = new FakeClock({ now: 5000 });
    const fs = new InMemoryFileSystem({ clock });
    fs.seed({ '/d/f': 'four' });
    await clock.advance(10);
    unwrapOk(await fs.writeFileAtomic('/d/g', 'x'));
    expect(unwrapOk(await fs.stat('/d/f'))).toEqual({
      kind: 'file',
      size: 4,
      mtimeMs: 5000,
      mode: 0o644,
    });
    expect(unwrapOk(await fs.stat('/d/g'))?.mtimeMs).toBe(5010);
    expect(unwrapOk(await fs.stat('/d'))?.kind).toBe('directory');
    expect(unwrapOk(await fs.stat('/'))?.kind).toBe('directory');
    expect(unwrapOk(await fs.stat('/missing'))).toBeNull();
    expect(unwrapOk(await fs.stat('/missing/x'))).toBeNull();
    expect(errCode(await fs.stat('/d/f/x'))).toBe('Io');
  });

  it('mtime is a counter without a clock', async () => {
    const fs = new InMemoryFileSystem();
    unwrapOk(await fs.writeFileAtomic('/a', ''));
    unwrapOk(await fs.writeFileAtomic('/b', ''));
    const a = unwrapOk(await fs.stat('/a'))?.mtimeMs ?? -1;
    const b = unwrapOk(await fs.stat('/b'))?.mtimeMs ?? -1;
    expect(b).toBeGreaterThan(a);
  });

  it('readDir lists direct children only', async () => {
    const fs = new InMemoryFileSystem();
    fs.seed({ '/r/a.txt': '', '/r/sub/b.txt': '', '/rx/c': '' });
    fs.symlink('/r/link', 'a.txt');
    const names = unwrapOk(await fs.readDir('/r'))
      .map((e) => `${e.kind}:${e.name}`)
      .sort();
    expect(names).toEqual(['directory:sub', 'file:a.txt', 'symlink:link']);
    expect(
      unwrapOk(await fs.readDir('/'))
        .map((e) => e.name)
        .sort(),
    ).toEqual(['r', 'rx']);
    expect(errCode(await fs.readDir('/r/a.txt'))).toBe('Io');
    expect(errCode(await fs.readDir('/nope'))).toBe('NotFound');
  });

  it('mkdirp creates parents, succeeds when present, fails when a file is in the way', async () => {
    const fs = new InMemoryFileSystem();
    unwrapOk(await fs.mkdirp('/a/b/c'));
    unwrapOk(await fs.mkdirp('/a/b/c'));
    unwrapOk(await fs.mkdirp('/'));
    expect(unwrapOk(await fs.stat('/a/b/c'))?.kind).toBe('directory');
    fs.seed({ '/f': '' });
    expect(errCode(await fs.mkdirp('/f/x'))).toBe('Io');
    expect(errCode(await fs.mkdirp('/f'))).toBe('Io');
    expect(errCode(await fs.mkdirp('rel'))).toBe('InvalidArgument');
  });

  it('remove deletes files and (recursively) directories; missing paths succeed', async () => {
    const fs = new InMemoryFileSystem();
    fs.seed({ '/d/a': '', '/d/s/b': '', '/keep': '' });
    expect(errCode(await fs.remove('/d', { recursive: false }))).toBe('Io');
    unwrapOk(await fs.remove('/d/a', { recursive: false }));
    unwrapOk(await fs.remove('/d', { recursive: true }));
    unwrapOk(await fs.remove('/d', { recursive: true }));
    unwrapOk(await fs.remove('/missing/deep', { recursive: true }));
    expect(fs.list().map((e) => e.path)).toEqual(['/keep']);
    expect(errCode(await fs.remove('/', { recursive: true }))).toBe('Io');
  });

  it('remove of an empty directory works without recursive', async () => {
    const fs = new InMemoryFileSystem();
    fs.seedDir('/empty');
    unwrapOk(await fs.remove('/empty', { recursive: false }));
    expect(await fs.exists('/empty')).toBe(false);
  });

  it('remove acts on a symbolic link, not its target', async () => {
    const fs = new InMemoryFileSystem();
    fs.seed({ '/t/x': 'keep' });
    fs.symlink('/l', '/t');
    unwrapOk(await fs.remove('/l', { recursive: true }));
    expect(fs.peekText('/t/x')).toBe('keep');
  });

  it('rename moves files and whole trees, replacing a file target', async () => {
    const fs = new InMemoryFileSystem();
    fs.seed({ '/a/x': '1', '/a/s/y': '2', '/t': 'old' });
    unwrapOk(await fs.rename('/a/x', '/t'));
    expect(fs.peekText('/t')).toBe('1');
    expect(await fs.exists('/a/x')).toBe(false);
    unwrapOk(await fs.rename('/a', '/b'));
    expect(fs.peekText('/b/s/y')).toBe('2');
    expect(await fs.exists('/a')).toBe(false);
    unwrapOk(await fs.rename('/b', '/b'));
  });

  it('rename failures', async () => {
    const fs = new InMemoryFileSystem();
    fs.seed({ '/a/x': '', '/d/z': '' });
    expect(errCode(await fs.rename('/missing', '/y'))).toBe('NotFound');
    expect(errCode(await fs.rename('/a/x', '/nodir/y'))).toBe('NotFound');
    expect(errCode(await fs.rename('/a/x', '/d'))).toBe('Io');
    expect(errCode(await fs.rename('/a', '/a/inside'))).toBe('Io');
    expect(errCode(await fs.rename('rel', '/y'))).toBe('InvalidArgument');
    expect(errCode(await fs.rename('/a/x', 'rel'))).toBe('InvalidArgument');
  });

  it('realpath resolves links (absolute and relative, chained)', async () => {
    const fs = new InMemoryFileSystem();
    fs.seed({ '/data/real/file.txt': 'x' });
    fs.symlink('/home/link', '/data/real');
    fs.symlink('/home/rel', '../data/real/file.txt');
    fs.symlink('/home/chain', '/home/link');
    expect(unwrapOk(await fs.realpath('/home/link/file.txt'))).toBe('/data/real/file.txt');
    expect(unwrapOk(await fs.realpath('/home/rel'))).toBe('/data/real/file.txt');
    expect(unwrapOk(await fs.realpath('/home/chain'))).toBe('/data/real');
    expect(unwrapOk(await fs.realpath('/'))).toBe('/');
    expect(errCode(await fs.realpath('/home/missing'))).toBe('NotFound');
    expect(fs.peekText('/home/link/file.txt')).toBe('x');
  });

  it('dangling links read as missing; loops are Io', async () => {
    const fs = new InMemoryFileSystem();
    fs.symlink('/dangling', '/nowhere');
    fs.symlink('/loop1', '/loop2');
    fs.symlink('/loop2', '/loop1');
    expect(unwrapOk(await fs.stat('/dangling'))).toBeNull();
    expect(await fs.exists('/dangling')).toBe(false);
    expect(errCode(await fs.readFile('/loop1'))).toBe('Io');
    expect(await fs.exists('/loop1')).toBe(false);
  });

  it('chmod requires a file', () => {
    const fs = new InMemoryFileSystem();
    fs.seedDir('/d');
    expect(() => {
      fs.chmod('/d', 0o755);
    }).toThrow(RangeError);
    expect(() => {
      fs.chmod('/missing', 0o755);
    }).toThrow(RangeError);
  });

  it('handles paths with spaces and non-ASCII names', async () => {
    const fs = new InMemoryFileSystem();
    unwrapOk(await fs.mkdirp('/répertoire avec espaces/日本'));
    unwrapOk(await fs.writeFileAtomic('/répertoire avec espaces/日本/😀 file.txt', 'ok'));
    expect(unwrapOk(await fs.readDir('/répertoire avec espaces/日本'))).toEqual([
      { name: '😀 file.txt', kind: 'file' },
    ]);
  });

  it('peek returns undefined for directories and missing files', () => {
    const fs = new InMemoryFileSystem();
    fs.seedDir('/d');
    expect(fs.peek('/d')).toBeUndefined();
    expect(fs.peek('/x')).toBeUndefined();
    expect(fs.peekText('/x')).toBeUndefined();
    expect(fs.peek('rel')).toBeUndefined();
  });

  it('handles a large file', async () => {
    const fs = new InMemoryFileSystem();
    const big = new Uint8Array(8 << 20).fill(0x61);
    unwrapOk(await fs.writeFileAtomic('/big', big));
    expect(unwrapOk(await fs.stat('/big'))?.size).toBe(8 << 20);
  });
});

describe('InMemoryFileSystem (Windows)', () => {
  it('accepts drive-letter paths with either separator, case-insensitively', async () => {
    const fs = new InMemoryFileSystem({ windows: true });
    fs.seed({ 'C:\\Users\\Dev\\Repo\\README.md': 'hi' });
    expect(unwrapOk(await fs.readText('c:/users/dev/repo/readme.md'))).toBe('hi');
    expect(unwrapOk(await fs.realpath('c:\\USERS\\dev\\repo\\readme.md'))).toBe(
      'C:\\Users\\Dev\\Repo\\README.md',
    );
    expect(fs.list().map((e) => e.path)).toContain('C:\\Users\\Dev\\Repo\\README.md');
  });

  it('keeps the first spelling of a name when rewritten with other case', async () => {
    const fs = new InMemoryFileSystem({ windows: true });
    fs.seed({ 'C:\\a\\File.txt': '1' });
    unwrapOk(await fs.writeFileAtomic('C:\\a\\FILE.TXT', '2'));
    expect(unwrapOk(await fs.readDir('C:\\a'))).toEqual([{ name: 'File.txt', kind: 'file' }]);
    expect(fs.writes).toEqual(['C:\\a\\File.txt']);
  });

  it('supports UNC paths and rejects POSIX-style or relative paths', async () => {
    const fs = new InMemoryFileSystem({ windows: true });
    unwrapOk(await fs.mkdirp('\\\\server\\share\\dir'));
    unwrapOk(await fs.writeFileAtomic('\\\\server\\share\\dir\\f.txt', 'x'));
    expect(unwrapOk(await fs.readText('//server/share/dir/f.txt'))).toBe('x');
    expect(unwrapOk(await fs.stat('\\\\server\\share'))?.kind).toBe('directory');
    expect(errCode(await fs.readText('/posix/style'))).toBe('InvalidArgument');
    expect(errCode(await fs.readText('dir\\f.txt'))).toBe('InvalidArgument');
    expect(errCode(await fs.readText('C:relative'))).toBe('InvalidArgument');
  });

  it('separate drives are separate trees', async () => {
    const fs = new InMemoryFileSystem({ windows: true });
    fs.seed({ 'C:\\x\\a': 'c', 'D:\\x\\a': 'd' });
    expect(unwrapOk(await fs.readText('d:\\x\\a'))).toBe('d');
    unwrapOk(await fs.remove('C:\\x', { recursive: true }));
    expect(await fs.exists('C:\\x\\a')).toBe(false);
    expect(await fs.exists('D:\\x\\a')).toBe(true);
    expect(await fs.exists('C:\\')).toBe(true);
  });
});
