import { describe, expect, it } from 'vitest';

import {
  joinRepoPath,
  parseRepoId,
  parseRepoPath,
  parseRepoRelativePath,
  unsafeRepoId,
  unsafeRepoPath,
  unsafeRepoRelativePath,
} from './paths.js';

describe('parseRepoRelativePath', () => {
  it.each([
    ['a', 'a'],
    ['a/b/c.txt', 'a/b/c.txt'],
    ['./a', 'a'],
    ['a/./b', 'a/b'],
    ['a//b', 'a/b'],
    ['a/b/', 'a/b'],
    ['././a/', 'a'],
    ['with space/\u00e9 file.txt', 'with space/\u00e9 file.txt'],
    ['\u65e5\u672c\u8a9e/\u30d5\u30a1\u30a4\u30eb', '\u65e5\u672c\u8a9e/\u30d5\u30a1\u30a4\u30eb'],
    ['a\\b', 'a\\b'],
    ['.hidden/.git', '.hidden/.git'],
    ['...', '...'],
    ['a/..b', 'a/..b'],
  ])('normalises %j to %j on POSIX', (input, expected) => {
    expect(parseRepoRelativePath(input)).toEqual({ ok: true, value: expected });
  });

  it('converts backslashes for Windows input', () => {
    expect(parseRepoRelativePath('a\\b\\c.txt', { windows: true })).toEqual({
      ok: true,
      value: 'a/b/c.txt',
    });
    expect(parseRepoRelativePath('a\\\\b\\', { windows: true })).toEqual({
      ok: true,
      value: 'a/b',
    });
  });

  it('rejects .. segments (both separators on Windows)', () => {
    for (const s of ['..', '../a', 'a/..', 'a/../b', 'a/b/../../..']) {
      expect(parseRepoRelativePath(s).ok).toBe(false);
    }
    expect(parseRepoRelativePath('a\\..\\b', { windows: true }).ok).toBe(false);
    expect(parseRepoRelativePath('a\\..\\b').ok).toBe(true);
  });

  it('rejects absolute paths', () => {
    expect(parseRepoRelativePath('/etc/passwd').ok).toBe(false);
    expect(parseRepoRelativePath('\\\\server\\share', { windows: true }).ok).toBe(false);
    expect(parseRepoRelativePath('C:\\x', { windows: true }).ok).toBe(false);
    expect(parseRepoRelativePath('C:/x', { windows: true }).ok).toBe(false);
    expect(parseRepoRelativePath('\\x', { windows: true }).ok).toBe(false);
    // On POSIX a colon is an ordinary character.
    expect(parseRepoRelativePath('C:/x').ok).toBe(true);
  });

  it.each(['', '.', './', '//', './.'])('rejects empty path %j', (s) => {
    const r = parseRepoRelativePath(s);
    expect(r.ok).toBe(false);
    if (!r.ok) expect(r.error.code).toBe('InvalidArgument');
  });

  it('rejects NUL', () => {
    expect(parseRepoRelativePath('a\0b').ok).toBe(false);
  });

  it('applies NFC only on request', () => {
    const nfd = 'e\u0301.txt';
    expect(parseRepoRelativePath(nfd)).toEqual({ ok: true, value: nfd });
    expect(parseRepoRelativePath(nfd, { nfc: true })).toEqual({ ok: true, value: '\u00e9.txt' });
  });

  it('handles very deep paths', () => {
    const deep = Array.from({ length: 5000 }, () => 'd').join('/');
    expect(parseRepoRelativePath(deep)).toEqual({ ok: true, value: deep });
  });

  it('unsafeRepoRelativePath throws for invalid input', () => {
    expect(unsafeRepoRelativePath('./a')).toBe('a');
    expect(() => unsafeRepoRelativePath('..')).toThrow(/unsafeRepoRelativePath/);
  });
});

describe('parseRepoPath', () => {
  it.each([
    '/',
    '/home/u/repo',
    '/with space/r',
    'C:\\Users\\u\\repo',
    'C:/Users/u',
    '\\\\srv\\share\\r',
  ])('accepts %j', (s) => {
    expect(parseRepoPath(s)).toEqual({ ok: true, value: s });
  });

  it.each(['', 'relative/path', './x', '~/x', 'C:', 'C:x', '\\\\', '/a\0b'])('rejects %j', (s) => {
    expect(parseRepoPath(s).ok).toBe(false);
  });

  it('unsafeRepoPath throws for invalid input', () => {
    expect(unsafeRepoPath('/x')).toBe('/x');
    expect(() => unsafeRepoPath('x')).toThrow(/unsafeRepoPath/);
  });
});

describe('joinRepoPath', () => {
  const rel = unsafeRepoRelativePath('src/a b.ts');
  it.each([
    ['/repo', '/repo/src/a b.ts'],
    ['/repo/', '/repo/src/a b.ts'],
    ['/repo///', '/repo/src/a b.ts'],
    ['/', '/src/a b.ts'],
    ['C:\\repo', 'C:\\repo\\src\\a b.ts'],
    ['C:\\repo\\', 'C:\\repo\\src\\a b.ts'],
    ['C:\\', 'C:\\src\\a b.ts'],
    // git on Windows reports roots with forward slashes; the join keeps that style.
    ['C:/repo', 'C:/repo/src/a b.ts'],
    ['C:/repo/', 'C:/repo/src/a b.ts'],
    ['C:/', 'C:/src/a b.ts'],
    ['\\\\srv\\share\\r', '\\\\srv\\share\\r\\src\\a b.ts'],
  ])('joins %j', (base, expected) => {
    expect(joinRepoPath(unsafeRepoPath(base), rel)).toBe(expected);
  });
});

describe('parseRepoId', () => {
  it('accepts opaque tokens', () => {
    expect(parseRepoId('repo-1')).toEqual({ ok: true, value: 'repo-1' });
    expect(unsafeRepoId('a1b2')).toBe('a1b2');
  });
  it.each(['', ' ', 'a b', 'a\nb', 'a\0b'])('rejects %j', (s) => {
    expect(parseRepoId(s).ok).toBe(false);
  });
  it('unsafeRepoId throws', () => {
    expect(() => unsafeRepoId('')).toThrow(/unsafeRepoId/);
  });
});
