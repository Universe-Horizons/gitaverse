import { describe, expect, it } from 'vitest';

import { code, fail, val } from './__fixtures__/helpers.js';
import {
  checkBranch,
  checkLogin,
  checkNumber,
  checkOwner,
  checkRef,
  clampPerPage,
  encodePath,
  normalizeHost,
  parseCursor,
  repoPath,
  resolveEndpoints,
  validLogin,
} from './config.js';

describe('resolveEndpoints', () => {
  it('derives https://<host>/api/v1 without a base URL', () => {
    expect(val(resolveEndpoints('Codeberg.ORG'))).toEqual({
      api: 'https://codeberg.org/api/v1',
      web: 'https://codeberg.org',
      origin: 'https://codeberg.org',
    });
    expect(val(resolveEndpoints('git.example.test:8443')).api).toBe(
      'https://git.example.test:8443/api/v1',
    );
    expect(val(resolveEndpoints('git.example.test.')).api).toBe('https://git.example.test/api/v1');
  });

  it('accepts web and API base URLs, sub-paths, http and ports', () => {
    expect(val(resolveEndpoints('h', 'https://g.test/')).api).toBe('https://g.test/api/v1');
    expect(val(resolveEndpoints('h', 'https://g.test/api/v1')).api).toBe('https://g.test/api/v1');
    expect(val(resolveEndpoints('h', 'https://g.test/api/v1/')).web).toBe('https://g.test');
    expect(val(resolveEndpoints('h', 'https://g.test/api/swagger')).web).toBe('https://g.test');
    expect(val(resolveEndpoints('h', 'https://g.test/gitea//')).api).toBe(
      'https://g.test/gitea/api/v1',
    );
    expect(val(resolveEndpoints('h', 'https://g.test/gitea/api/v1')).web).toBe(
      'https://g.test/gitea',
    );
    expect(val(resolveEndpoints('h', 'http://10.0.0.5:3000')).origin).toBe('http://10.0.0.5:3000');
    expect(val(resolveEndpoints('h', 'https://G.TEST/Git')).web).toBe('https://g.test/Git');
  });

  it('rejects bad hosts and base URLs', () => {
    for (const host of ['', ' ', 'a b', 'a/b', 'a@b', 'a?b', 'a#b', 'a\\b'])
      expect(code(resolveEndpoints(host))).toBe('InvalidArgument');
    for (const base of [
      'nope',
      'ftp://x',
      'file:///etc',
      'javascript:alert(1)',
      'https://u:p@g.test',
    ])
      expect(code(resolveEndpoints('h', base))).toBe('InvalidArgument');
  });

  it('never echoes credentials from a rejected base URL', () => {
    const e = fail(resolveEndpoints('h', 'https://user:hunter2@g.test'));
    expect(JSON.stringify(e)).not.toContain('hunter2');
  });
});

describe('normalizeHost', () => {
  it('lower-cases, trims and drops trailing dots', () => {
    expect(normalizeHost(' Git.Example.TEST ')).toBe('git.example.test');
    expect(normalizeHost('a.b.')).toBe('a.b');
    expect(normalizeHost('a.b.:3000')).toBe('a.b:3000');
  });
});

describe('repoPath', () => {
  it('encodes each segment', () => {
    expect(val(repoPath({ host: 'h', owner: 'o', name: 'n' }))).toBe('o/n');
    expect(val(repoPath({ host: 'h', owner: 'My.Org_1-x', name: '.profile' }))).toBe(
      'My.Org_1-x/.profile',
    );
  });

  it('rejects separators, dots-only, spaces, unicode, control characters and long names', () => {
    const bad = [
      '',
      '.',
      '..',
      '...',
      'a/b',
      'a\\b',
      'a b',
      'a%2fb',
      'a?b',
      'a#b',
      'é',
      'a\0b',
      'a\nb',
      'x'.repeat(256),
    ];
    for (const s of bad) {
      expect(code(repoPath({ host: 'h', owner: s, name: 'n' }))).toBe('InvalidArgument');
      expect(code(repoPath({ host: 'h', owner: 'o', name: s }))).toBe('InvalidArgument');
      expect(code(checkOwner(s))).toBe('InvalidArgument');
    }
  });
});

describe('input validators', () => {
  it('logins', () => {
    for (const l of ['ann', 'a_b', 'a.b-c', '_x', 'X9']) expect(validLogin(l)).toBe(true);
    for (const l of ['', '-a', '.a', 'a b', 'a/b', 'a&b', 'a=b', 'é', 'x'.repeat(256), 'a\nb']) {
      expect(validLogin(l)).toBe(false);
      expect(code(checkLogin(l, 'user'))).toBe('InvalidArgument');
    }
    expect(val(checkLogin('ok', 'user'))).toBe('ok');
  });

  it('numbers', () => {
    expect(val(checkNumber(1))).toBe(1);
    for (const n of [0, -1, 0.5, Number.NaN, Infinity, 2 ** 53])
      expect(code(checkNumber(n))).toBe('InvalidArgument');
  });

  it('refs and branches', () => {
    for (const r of ['main', 'feature/x', 'release-1.0', 'ünï', 'a@b']) {
      expect(val(checkRef(r))).toBe(r);
      expect(val(checkBranch(r))).toBe(r);
    }
    for (const r of [
      '',
      'a b',
      'a..b',
      '/a',
      'a/',
      'a~1',
      'a^',
      'a:b',
      'a?b',
      'a*',
      'a[',
      'a\\b',
      'a\tb',
      'a\0',
      'x'.repeat(1025),
    ])
      expect(code(checkRef(r))).toBe('InvalidArgument');
  });

  it('encodePath keeps slashes and encodes the rest', () => {
    expect(encodePath('a b/c#d/é')).toBe('a%20b/c%23d/%C3%A9');
    expect(encodePath('plain')).toBe('plain');
  });

  it('clampPerPage', () => {
    expect(clampPerPage(undefined)).toBe(30);
    expect(clampPerPage(Number.NaN)).toBe(30);
    expect(clampPerPage(Infinity)).toBe(30);
    expect(clampPerPage(0)).toBe(1);
    expect(clampPerPage(-5)).toBe(1);
    expect(clampPerPage(5.9)).toBe(5);
    expect(clampPerPage(1000)).toBe(100);
  });

  it('parseCursor', () => {
    expect(val(parseCursor(undefined))).toBe(1);
    expect(val(parseCursor('12'))).toBe(12);
    for (const c of ['', '0', '01', '-1', '1.5', 'a', '1234567', ' 1', 'http://evil'])
      expect(code(parseCursor(c))).toBe('InvalidArgument');
  });
});
