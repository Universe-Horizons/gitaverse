/** Path resolution and containment: traversal, absolute input, `.git`, Windows rules, symlinks. */
import { describe, expect, it } from 'vitest';

import { unsafeRepoPath } from '@git-averse/domain';
import { InMemoryFileSystem } from '@git-averse/testing';

import { locate, resolveWorktreePath } from './paths.js';

const posix = unsafeRepoPath('/repo');
const win = unsafeRepoPath('C:\\work\\repo');

function rel(root: typeof posix, input: string): string {
  const r = resolveWorktreePath(root, input);
  if (!r.ok) throw new Error(`expected ok for ${input}: ${r.error.message.key}`);
  return r.value.rel;
}

function key(root: typeof posix | null, input: string): string {
  const r = resolveWorktreePath(root, input);
  if (r.ok) throw new Error(`expected an error for ${JSON.stringify(input)}`);
  return r.error.message.key;
}

describe('resolveWorktreePath', () => {
  it('accepts relative, dotted and absolute-inside paths and builds the native path', () => {
    expect(rel(posix, 'a/b.txt')).toBe('a/b.txt');
    expect(rel(posix, './a//b.txt')).toBe('a/b.txt');
    expect(rel(posix, '/repo/a/b.txt')).toBe('a/b.txt');
    const r = resolveWorktreePath(posix, 'a/b.txt');
    expect(r.ok && r.value.abs).toBe('/repo/a/b.txt');
  });

  it('keeps unicode, spaces and unusual characters', () => {
    expect(rel(posix, 'dir with space/ünï cødé/файл 😀.md')).toBe(
      'dir with space/ünï cødé/файл 😀.md',
    );
    expect(rel(posix, "it's #1 [a] (b).txt")).toBe("it's #1 [a] (b).txt");
  });

  it('rejects traversal in every spelling', () => {
    for (const input of [
      '../x',
      'a/../../x',
      '..',
      'a/..',
      '/repo/../etc/passwd',
      'a/b/../../..',
    ]) {
      expect(key(posix, input), input).toMatch(/^files\.path\./);
    }
  });

  it('rejects absolute paths outside the worktree, including look-alike prefixes', () => {
    expect(key(posix, '/etc/passwd')).toBe('files.path.outside');
    expect(key(posix, '/repo2/a')).toBe('files.path.outside');
    expect(key(posix, '/')).toBe('files.path.outside');
  });

  it('rejects empty input, NUL, the worktree itself and directories', () => {
    expect(key(posix, '')).toBe('files.path.invalid');
    expect(key(posix, 'a\0b')).toBe('files.path.invalid');
    expect(key(posix, '/repo')).toBe('files.path.invalid');
    expect(key(posix, '/repo/')).toBe('files.path.invalid');
    expect(key(posix, 'dir/')).toBe('files.path.directory');
    expect(key(posix, '.')).toBe('files.path.invalid');
  });

  it('rejects a bare repository', () => {
    const r = resolveWorktreePath(null, 'a');
    expect(!r.ok && r.error.code).toBe('PreconditionFailed');
  });

  it('refuses anything inside .git in every spelling git recognises', () => {
    for (const input of [
      '.git/config',
      '.git/hooks/pre-commit',
      'sub/.git/config',
      '.GIT/config',
      '.Git/HEAD',
      'git~1/config',
      '.git./config',
      '.git /config',
      '.git...',
    ]) {
      expect(key(posix, input), input).toBe('files.path.gitDir');
    }
    // Names that merely contain .git are fine.
    expect(rel(posix, '.github/workflows/ci.yml')).toBe('.github/workflows/ci.yml');
    expect(rel(posix, '.gitignore')).toBe('.gitignore');
    expect(rel(posix, 'a.git/b')).toBe('a.git/b');
  });

  describe('Windows worktrees', () => {
    it('converts backslashes and accepts absolute paths case-insensitively', () => {
      expect(rel(win, 'a\\b.txt')).toBe('a/b.txt');
      expect(rel(win, 'c:\\WORK\\repo\\a\\b.txt')).toBe('a/b.txt');
      expect(rel(win, 'C:/work/repo/a/b.txt')).toBe('a/b.txt');
      const r = resolveWorktreePath(win, 'a/b.txt');
      expect(r.ok && r.value.abs).toBe('C:\\work\\repo\\a\\b.txt');
    });

    it('rejects other drives, UNC shares and traversal with backslashes', () => {
      expect(key(win, 'D:\\other\\a.txt')).toBe('files.path.outside');
      expect(key(win, '\\\\server\\share\\a.txt')).toBe('files.path.outside');
      expect(key(win, '..\\x')).toMatch(/^files\.path\./);
    });

    it('rejects names Windows cannot hold', () => {
      for (const input of [
        'CON',
        'dir/nul.txt',
        'com1',
        'x/a:b',
        'a.txt:stream',
        'x*y',
        'x?',
        'a/b.',
        'a /b',
      ]) {
        expect(key(win, input), input).toBe('files.path.windowsName');
      }
    });

    it('does not apply Windows name rules on POSIX worktrees', () => {
      expect(rel(posix, 'CON')).toBe('CON');
      expect(rel(posix, 'a:b')).toBe('a:b');
      expect(rel(posix, 'back\\slash')).toBe('back\\slash');
    });
  });
});

describe('locate', () => {
  function setup(): InMemoryFileSystem {
    const fs = new InMemoryFileSystem();
    fs.seedDir('/repo');
    fs.seedDir('/outside');
    fs.seed({ '/repo/a.txt': 'a', '/repo/sub/b.txt': 'b', '/outside/secret.txt': 's' });
    return fs;
  }
  const at = (input: string) => {
    const r = resolveWorktreePath(posix, input);
    if (!r.ok) throw new Error('bad test path');
    return r.value;
  };

  it('reports an existing regular file', async () => {
    const r = await locate(setup(), at('a.txt'));
    expect(r).toEqual({ ok: true, value: { exists: true, symlink: false, missingDirs: [] } });
  });

  it('reports a missing file whose directory exists', async () => {
    const r = await locate(setup(), at('sub/new.txt'));
    expect(r).toEqual({ ok: true, value: { exists: false, symlink: false, missingDirs: [] } });
  });

  it('lists the missing directories outermost first', async () => {
    const r = await locate(setup(), at('sub/x/y/new.txt'));
    expect(r).toEqual({
      ok: true,
      value: { exists: false, symlink: false, missingDirs: ['sub/x', 'sub/x/y'] },
    });
  });

  it('flags a symbolic link that resolves inside the worktree', async () => {
    const fs = setup();
    fs.symlink('/repo/link.txt', '/repo/a.txt');
    const r = await locate(fs, at('link.txt'));
    expect(r).toEqual({ ok: true, value: { exists: true, symlink: true, missingDirs: [] } });
  });

  it('flags a link whose name differs from its target only in case (case-sensitive fs)', async () => {
    const fs = setup();
    fs.symlink('/repo/A.txt', '/repo/a.txt');
    const r = await locate(fs, at('A.txt'));
    expect(r).toEqual({ ok: true, value: { exists: true, symlink: true, missingDirs: [] } });
  });

  it('refuses a file symlink pointing outside the worktree', async () => {
    const fs = setup();
    fs.symlink('/repo/evil.txt', '/outside/secret.txt');
    const r = await locate(fs, at('evil.txt'));
    expect(!r.ok && r.error.message.key).toBe('files.path.escape');
  });

  it('refuses a directory symlink that leads outside, for existing and new files', async () => {
    const fs = setup();
    fs.symlink('/repo/out', '/outside');
    const existing = await locate(fs, at('out/secret.txt'));
    expect(!existing.ok && existing.error.message.key).toBe('files.path.escape');
    const created = await locate(fs, at('out/new.txt'));
    expect(!created.ok && created.error.message.key).toBe('files.path.escape');
    const deep = await locate(fs, at('out/deeper/new.txt'));
    expect(!deep.ok && deep.error.message.key).toBe('files.path.escape');
  });

  it('refuses a dangling symbolic link as the target of a new file', async () => {
    const fs = setup();
    fs.symlink('/repo/dangling.txt', '/outside/missing.txt');
    const r = await locate(fs, at('dangling.txt'));
    expect(!r.ok && r.error.message.key).toBe('files.path.escape');
  });

  it('follows a worktree root that is itself a symbolic link', async () => {
    const fs = new InMemoryFileSystem();
    fs.seedDir('/real');
    fs.seed({ '/real/a.txt': 'a' });
    fs.symlink('/repo', '/real');
    const r = await locate(fs, at('a.txt'));
    expect(r).toEqual({ ok: true, value: { exists: true, symlink: false, missingDirs: [] } });
  });

  it('passes file system failures through', async () => {
    const fs = setup();
    fs.failNext('realpath', 'Io');
    const r = await locate(fs, at('a.txt'));
    expect(!r.ok && r.error.code).toBe('Io');
  });

  it('honours cancellation', async () => {
    const ctl = new AbortController();
    ctl.abort();
    const r = await locate(setup(), at('a.txt'), { signal: ctl.signal });
    expect(!r.ok && r.error.code).toBe('Cancelled');
  });

  it('works with Windows worktrees on a case-insensitive file system', async () => {
    const fs = new InMemoryFileSystem({ windows: true });
    fs.seedDir('C:\\work\\repo');
    fs.seed({ 'C:\\work\\repo\\A.txt': 'a' });
    const w = resolveWorktreePath(win, 'a.TXT');
    expect(w.ok).toBe(true);
    if (!w.ok) return;
    const r = await locate(fs, w.value);
    expect(r).toEqual({ ok: true, value: { exists: true, symlink: false, missingDirs: [] } });
  });
});

describe('Windows drive-relative input', () => {
  it('is refused as invalid rather than treated as relative', () => {
    expect(key(win, 'a:b')).toBe('files.path.invalid');
  });
});
