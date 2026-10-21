import { describe, expect, it } from 'vitest';

import {
  familyUrl,
  parseDcRemotePath,
  queryString,
  repoPath,
  resolveServerBase,
  sameServerHost,
  stripUserinfo,
  validSegment,
} from './urls.js';

const rootOf = (host: string, base?: string): string => {
  const r = resolveServerBase(host, base);
  if (!r.ok) throw new Error(r.error.code);
  return r.value.root;
};

describe('resolveServerBase', () => {
  it.each([
    ['git.example', undefined, 'https://git.example'],
    ['git.example', '', 'https://git.example'],
    ['git.example:8443', undefined, 'https://git.example:8443'],
    ['h', 'https://git.example/', 'https://git.example'],
    ['h', 'https://git.example/bitbucket', 'https://git.example/bitbucket'],
    ['h', 'https://git.example/bitbucket///', 'https://git.example/bitbucket'],
    ['h', 'https://git.example/bitbucket/rest/api/1.0', 'https://git.example/bitbucket'],
    ['h', 'https://git.example/bitbucket/rest/api/latest/', 'https://git.example/bitbucket'],
    ['h', 'https://git.example/rest', 'https://git.example'],
    ['h', 'http://git.example:7990', 'http://git.example:7990'],
    ['h', 'https://user:pw@git.example/x', 'https://git.example/x'],
    ['h', '  https://GIT.example/x  ', 'https://git.example/x'],
    ['h', 'https://git.example//a//b', 'https://git.example/a/b'],
  ])('%s + %s -> %s', (host, base, root) => {
    expect(rootOf(host, base)).toBe(root);
  });

  it.each(['not a url', 'ftp://git.example', 'file:///etc/passwd', 'javascript:alert(1)'])(
    'rejects %s',
    (base) => {
      const r = resolveServerBase('h', base);
      expect(r.ok).toBe(false);
      if (!r.ok) expect(r.error.code).toBe('InvalidArgument');
    },
  );

  it('never keeps credentials from the base URL', () => {
    expect(rootOf('h', 'https://u:secret-pw@x.example/p')).not.toContain('secret-pw');
  });
});

describe('familyUrl and queryString', () => {
  it('builds the REST families below the context path', () => {
    const root = 'https://h/ctx';
    expect(familyUrl(root, 'api', '/repos')).toBe('https://h/ctx/rest/api/1.0/repos');
    expect(familyUrl(root, 'ssh', '/keys')).toBe('https://h/ctx/rest/ssh/1.0/keys');
    expect(familyUrl(root, 'build', '/commits/x')).toBe(
      'https://h/ctx/rest/build-status/1.0/commits/x',
    );
    expect(familyUrl(root, 'branchUtils', '/b')).toBe('https://h/ctx/rest/branch-utils/1.0/b');
    expect(familyUrl(root, 'root', '/plugins/x')).toBe('https://h/ctx/plugins/x');
  });

  it('encodes values, skips undefined', () => {
    expect(queryString({})).toBe('');
    expect(queryString({ a: undefined })).toBe('');
    expect(queryString({ q: 'a b&c=d', n: 3, u: undefined, 'role.1': 'X' })).toBe(
      '?q=a%20b%26c%3Dd&n=3&role.1=X',
    );
    expect(queryString({ q: 'ü日' })).toBe('?q=%C3%BC%E6%97%A5');
  });
});

describe('validSegment and repoPath', () => {
  it.each(['PRJ', '~jdoe', 'my.repo', 'ü', 'a b'])('accepts %s', (s) => {
    expect(validSegment(s)).toBe(true);
  });

  it.each(['', '.', '..', 'a/b', 'a\\b', 'a\nb', 'a\u0000', 'x'.repeat(256)])('rejects %j', (s) => {
    expect(validSegment(s)).toBe(false);
  });

  it('encodes the repository path', () => {
    const p = repoPath({ host: 'h', owner: '~jdoe', name: 'my repo' });
    expect(p).toEqual({ ok: true, value: '/projects/~jdoe/repos/my%20repo' });
  });

  it('refuses injection through owner or name', () => {
    for (const id of [
      { host: 'h', owner: '../x', name: 'a' },
      { host: 'h', owner: 'A', name: 'a/../../b' },
      { host: 'h', owner: 'A?x=1', name: '..' },
    ]) {
      const p = repoPath(id);
      if (p.ok) expect(p.value).not.toMatch(/\.\.|\?/);
      else expect(p.error.code).toBe('InvalidArgument');
    }
  });
});

describe('stripUserinfo / sameServerHost', () => {
  it('removes user and password', () => {
    expect(stripUserinfo('https://ann:pw@h:8443/scm/a/b.git')).toBe('https://h:8443/scm/a/b.git');
    expect(stripUserinfo('ssh://git@h:7999/a/b.git')).toBe('ssh://h:7999/a/b.git');
    expect(stripUserinfo('https://h/x')).toBe('https://h/x');
    expect(stripUserinfo('not a url')).toBe('not a url');
  });

  it('compares hosts without ports and case', () => {
    expect(sameServerHost('Git.Example:7999', 'git.example:8443')).toBe(true);
    expect(sameServerHost('git.example.', 'git.example')).toBe(true);
    expect(sameServerHost('[::1]:7999', '[::1]')).toBe(true);
    expect(sameServerHost('a.example', 'b.example')).toBe(false);
  });
});

describe('parseDcRemotePath', () => {
  const p = (path: string, scheme: 'https' | 'http' | 'ssh' | 'git') =>
    parseDcRemotePath({ host: 'h', path, scheme });

  it('reads scm/KEY/slug over http(s), with and without a context path', () => {
    expect(p('scm/PRJ/app', 'https')).toEqual({ host: 'h', owner: 'PRJ', name: 'app' });
    expect(p('bitbucket/scm/PRJ/app', 'https')).toEqual({ host: 'h', owner: 'PRJ', name: 'app' });
    expect(p('a/b/SCM/~jdoe/app', 'http')).toEqual({ host: 'h', owner: '~jdoe', name: 'app' });
  });

  it('reads KEY/slug over ssh and git', () => {
    expect(p('PRJ/app', 'ssh')).toEqual({ host: 'h', owner: 'PRJ', name: 'app' });
    expect(p('~jdoe/app', 'git')).toEqual({ host: 'h', owner: '~jdoe', name: 'app' });
  });

  it.each([
    ['PRJ/app', 'https'],
    ['scm/PRJ', 'https'],
    ['scm/PRJ/app/extra', 'https'],
    ['x/PRJ/app', 'https'],
    ['a/b/c', 'ssh'],
    ['app', 'ssh'],
    ['scm//app', 'https'],
    ['scm/../app', 'https'],
  ] as const)('%s over %s is not a repository', (path, scheme) => {
    expect(p(path, scheme)).toBeUndefined();
  });
});
