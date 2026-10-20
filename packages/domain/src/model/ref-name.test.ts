import { describe, expect, it } from 'vitest';

import { parseRefName, refKind, shortRef, unsafeRefName } from './ref-name.js';

const valid = [
  'refs/heads/main',
  'refs/heads/feature/x',
  'refs/tags/v1.0.0',
  'refs/remotes/origin/main',
  'refs/stash',
  'refs/heads/\u00fcnic\u00f8de',
  'refs/heads/a-b_c+d=e,f',
  'refs/heads/foo.bar',
  'refs/heads/a@b',
  'refs/heads/@',
  'refs/heads/a.lockx',
  'refs/heads/a{b',
  'refs/heads/-x',
  'a/b',
  'refs/heads/\u{1f600}',
];

const invalid: [string, string][] = [
  ['', 'empty'],
  ['@', 'single @'],
  ['main', 'one level'],
  ['refs//heads/x', 'double slash'],
  ['/refs/heads/x', 'leading slash'],
  ['refs/heads/x/', 'trailing slash'],
  ['refs/heads/x.', 'trailing dot'],
  ['refs/heads/a..b', 'consecutive dots'],
  ['refs/heads/..', 'dotdot component'],
  ['refs/heads/.hidden', 'component starting with dot'],
  ['refs/.heads/x', 'middle component starting with dot'],
  ['refs/heads/x.lock', 'component ending .lock'],
  ['refs/heads.lock/x', 'middle component ending .lock'],
  ['refs/heads/a@{b', '@{'],
  ['refs/heads/a@{0}', '@{0}'],
  ['refs/heads/a b', 'space'],
  ['refs/heads/a\tb', 'tab'],
  ['refs/heads/a\nb', 'newline'],
  ['refs/heads/a\0b', 'NUL'],
  ['refs/heads/a\x1fb', 'control 0x1f'],
  ['refs/heads/a\x7fb', 'DEL'],
  ['refs/heads/a~b', 'tilde'],
  ['refs/heads/a^b', 'caret'],
  ['refs/heads/a:b', 'colon'],
  ['refs/heads/a?b', 'question'],
  ['refs/heads/a[b', 'bracket'],
  ['refs/heads/a\\b', 'backslash'],
  ['refs/heads/a*b', 'star'],
  ['-refs/heads/x', 'leading dash (argv safety)'],
  ['--force/x', 'option lookalike'],
];

describe('parseRefName', () => {
  it.each(valid)('accepts %j', (s) => {
    expect(parseRefName(s)).toEqual({ ok: true, value: s });
  });

  it.each(invalid)('rejects %j (%s)', (s) => {
    const r = parseRefName(s);
    expect(r.ok).toBe(false);
    if (!r.ok) expect(r.error.code).toBe('InvalidArgument');
  });

  it('allows exactly one * with allowPattern', () => {
    expect(parseRefName('refs/heads/*', { allowPattern: true }).ok).toBe(true);
    expect(parseRefName('refs/heads/feat*', { allowPattern: true }).ok).toBe(true);
    expect(parseRefName('refs/*/x', { allowPattern: true }).ok).toBe(true);
    expect(parseRefName('refs/heads/*/*', { allowPattern: true }).ok).toBe(false);
    expect(parseRefName('refs/heads/*', { allowPattern: false }).ok).toBe(false);
  });

  it('handles very long names', () => {
    expect(parseRefName(`refs/heads/${'a'.repeat(100_000)}`).ok).toBe(true);
  });

  it('unsafeRefName throws on invalid input', () => {
    expect(unsafeRefName('refs/heads/x')).toBe('refs/heads/x');
    expect(() => unsafeRefName('x')).toThrow(/unsafeRefName/);
  });
});

describe('refKind', () => {
  it.each([
    ['refs/heads/main', 'branch'],
    ['refs/heads/refs/tags/x', 'branch'],
    ['refs/remotes/origin/main', 'remoteBranch'],
    ['refs/remotes/origin/HEAD', 'remoteBranch'],
    ['refs/tags/v1', 'tag'],
    ['refs/stash', 'stash'],
    ['refs/stash/x', 'other'],
    ['refs/notes/commits', 'note'],
    ['refs/bisect/bad', 'internal'],
    ['refs/replace/abc', 'internal'],
    ['refs/original/refs/heads/main', 'internal'],
    ['refs/worktree/x', 'internal'],
    ['refs/git-averse/undo', 'internal'],
    ['refs/pull/1/head', 'other'],
    ['refs/changes/1', 'other'],
    ['foo/bar', 'other'],
    ['refs/headsx/y', 'other'],
  ] as const)('%s is %s', (name, kind) => {
    expect(refKind(unsafeRefName(name))).toBe(kind);
  });
});

describe('shortRef', () => {
  it.each([
    ['refs/heads/main', 'main'],
    ['refs/heads/feature/x', 'feature/x'],
    ['refs/remotes/origin/main', 'origin/main'],
    ['refs/tags/v1', 'v1'],
    ['refs/notes/commits', 'commits'],
    ['refs/stash', 'stash'],
    ['refs/pull/1/head', 'pull/1/head'],
    ['foo/bar', 'foo/bar'],
  ])('%s -> %s', (name, short) => {
    expect(shortRef(unsafeRefName(name))).toBe(short);
  });
});
