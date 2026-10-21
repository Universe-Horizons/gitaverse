import { describe, expect, it } from 'vitest';

import { render } from './__fixtures__/render.js';
import {
  checkLogin,
  checkNumber,
  checkRef,
  clampPerPage,
  encodePath,
  isDotCom,
  isGheCloud,
  normalizeHost,
  parseCursor,
  repoPath,
  resolveEndpoints,
  validLogin,
} from './config.js';

const eps = (host: string, base?: string) => {
  const r = resolveEndpoints(host, base);
  if (!r.ok) throw new Error(`unexpected Err ${r.error.code}`);
  return r.value;
};

describe('resolveEndpoints', () => {
  it('github.com and its aliases use api.github.com', () => {
    for (const h of [
      'github.com',
      'GitHub.com',
      'www.github.com',
      'api.github.com',
      'github.com.',
    ]) {
      expect(eps(h)).toEqual({
        rest: 'https://api.github.com',
        graphql: 'https://api.github.com/graphql',
        web: 'https://github.com',
        origin: 'https://api.github.com',
      });
    }
  });

  it('GitHub Enterprise Cloud with data residency uses api.<host>', () => {
    const e = eps('octocorp.ghe.com');
    expect(e.rest).toBe('https://api.octocorp.ghe.com');
    expect(e.graphql).toBe('https://api.octocorp.ghe.com/graphql');
    expect(e.web).toBe('https://octocorp.ghe.com');
  });

  it('GitHub Enterprise Server uses /api/v3 and /api/graphql on the host', () => {
    const e = eps('ghe.example.com:8443');
    expect(e.rest).toBe('https://ghe.example.com:8443/api/v3');
    expect(e.graphql).toBe('https://ghe.example.com:8443/api/graphql');
    expect(e.origin).toBe('https://ghe.example.com:8443');
  });

  it.each([
    ['https://ghe.example.com', 'https://ghe.example.com/api/v3'],
    ['https://ghe.example.com/', 'https://ghe.example.com/api/v3'],
    ['https://ghe.example.com/api/v3', 'https://ghe.example.com/api/v3'],
    ['https://ghe.example.com/api/v3///', 'https://ghe.example.com/api/v3'],
    ['https://ghe.example.com/api/graphql', 'https://ghe.example.com/api/v3'],
    ['https://ghe.example.com/git/api/v3', 'https://ghe.example.com/git/api/v3'],
    ['https://ghe.example.com/git', 'https://ghe.example.com/git/api/v3'],
    ['http://127.0.0.1:3000', 'http://127.0.0.1:3000/api/v3'],
  ])('baseUrl %s gives REST base %s', (base, rest) => {
    expect(eps('ghe.example.com', base).rest).toBe(rest);
  });

  it('a baseUrl for api.github.com uses the /graphql form', () => {
    const e = eps('github.com', 'https://api.github.com');
    expect(e.graphql).toBe('https://api.github.com/graphql');
    expect(e.web).toBe('https://github.com');
  });

  it('a baseUrl for api.<x>.ghe.com derives the web origin', () => {
    const e = eps('x.ghe.com', 'https://api.x.ghe.com');
    expect(e.web).toBe('https://x.ghe.com');
    expect(e.graphql).toBe('https://api.x.ghe.com/graphql');
  });

  it.each(['ftp://ghe.example.com', 'not a url', 'https://user:pw@ghe.example.com', 'file:///etc'])(
    'rejects baseUrl %s',
    (base) => {
      const r = resolveEndpoints('ghe.example.com', base);
      expect(r.ok).toBe(false);
      if (!r.ok) expect(r.error.code).toBe('InvalidArgument');
    },
  );

  it.each(['', 'a b', 'host/path', 'user@host', 'host?x', 'host#x', 'a\\b'])(
    'rejects host %j',
    (h) => {
      expect(resolveEndpoints(h).ok).toBe(false);
    },
  );

  it('never puts credentials of a rejected baseUrl into the error', () => {
    const r = resolveEndpoints('x.example.com', 'https://user:hunter2@x.example.com');
    expect(JSON.stringify(r)).not.toContain('hunter2');
  });
});

describe('host helpers', () => {
  it('normalizes and classifies hosts', () => {
    expect(normalizeHost('  GitHub.COM. ')).toBe('github.com');
    expect(isDotCom('ssh.github.com')).toBe(true);
    expect(isDotCom('gist.github.com')).toBe(false);
    expect(isGheCloud('a.ghe.com')).toBe(true);
    expect(isGheCloud('ghe.com')).toBe(false);
  });
});

describe('repoPath', () => {
  const id = (owner: string, name: string) => ({ host: 'github.com', owner, name });

  it('encodes and joins owner and name', () => {
    const r = repoPath(id('acme', 'app.js'));
    expect(r).toEqual({ ok: true, value: 'acme/app.js' });
  });

  it.each([
    ['', 'app'],
    ['ac/me', 'app'],
    ['..', 'app'],
    ['acme', '..'],
    ['acme', '.'],
    ['acme', ''],
    ['acme', 'a/b'],
    ['acme', 'a b'],
    ['acme', 'app?x=1'],
    ['acme', 'app#frag'],
    ['acme', '%2e%2e'],
    ['-acme', 'app'],
    ['acme..evil', 'app'],
    ['acme.', 'app'],
    ['acmé', 'app'],
    ['acme', 'app\n'],
  ])('rejects owner %j name %j', (owner, name) => {
    const r = repoPath(id(owner, name));
    expect(r.ok).toBe(false);
    if (!r.ok) expect(r.error.code).toBe('InvalidArgument');
  });

  it('accepts dots, dashes and underscores', () => {
    expect(repoPath(id('my-org', '.github')).ok).toBe(true);
    expect(repoPath(id('a1', 'my_repo-2.0')).ok).toBe(true);
  });
});

describe('logins, numbers, refs', () => {
  it('validLogin', () => {
    for (const ok of ['octocat', 'a', 'dependabot[bot]', 'a-b-c', 'X9'])
      expect(validLogin(ok)).toBe(true);
    for (const bad of ['', '-a', 'a b', 'a\nb', 'a:b', 'a"b', 'a/b', 'x'.repeat(101), 'é'])
      expect(validLogin(bad)).toBe(false);
  });

  it('checkLogin names the purpose', () => {
    const r = checkLogin('a b', 'reviewer');
    expect(r.ok).toBe(false);
    if (!r.ok) expect(render(r.error)).toContain('reviewer');
  });

  it('checkNumber accepts positive safe integers only', () => {
    expect(checkNumber(1).ok).toBe(true);
    for (const n of [0, -1, 1.5, Number.NaN, Number.POSITIVE_INFINITY, 2 ** 60])
      expect(checkNumber(n).ok).toBe(false);
  });

  it('checkRef refuses control chars, spaces, traversal and git-illegal characters', () => {
    for (const ok of [
      'main',
      'feature/x',
      'release-1.0',
      'ünï',
      'a'.repeat(1024),
      '6dcb09b5b57875f334f61aebed695e2e4193db5e',
    ])
      expect(checkRef(ok).ok).toBe(true);
    for (const bad of [
      '',
      'a b',
      'a\tb',
      'a\nb',
      'a..b',
      '/a',
      'a/',
      'a~1',
      'a^',
      'a:b',
      'a?b',
      'a*b',
      'a[b',
      'a\\b',
      'a\u0000b',
      'a'.repeat(1025),
    ])
      expect(checkRef(bad).ok).toBe(false);
  });

  it('encodePath encodes each segment and keeps slashes', () => {
    expect(encodePath('feature/a b/c#d')).toBe('feature/a%20b/c%23d');
    expect(encodePath('ünï')).toBe('%C3%BCn%C3%AF');
  });
});

describe('paging inputs', () => {
  it('clamps perPage to 1..100 with default 30', () => {
    expect(clampPerPage(undefined)).toBe(30);
    expect(clampPerPage(0)).toBe(1);
    expect(clampPerPage(-5)).toBe(1);
    expect(clampPerPage(500)).toBe(100);
    expect(clampPerPage(10.9)).toBe(10);
    expect(clampPerPage(Number.NaN)).toBe(30);
    expect(clampPerPage(Number.POSITIVE_INFINITY)).toBe(30);
  });

  it('parses cursors as page numbers only', () => {
    expect(parseCursor(undefined)).toEqual({ ok: true, value: 1 });
    expect(parseCursor('12')).toEqual({ ok: true, value: 12 });
    for (const bad of [
      '0',
      '-1',
      '1.5',
      'abc',
      'https://evil.example/?page=2',
      '1234567',
      '',
      ' 2',
    ])
      expect(parseCursor(bad).ok).toBe(false);
  });
});
