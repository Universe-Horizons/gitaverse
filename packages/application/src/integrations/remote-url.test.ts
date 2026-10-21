import { describe, expect, it } from 'vitest';

import {
  genericRepoId,
  parseRemoteUrl,
  repoFullName,
  repoIdOfRemote,
  sameRepo,
} from './remote-url.js';

describe('parseRemoteUrl', () => {
  it.each([
    ['https://github.com/acme/app.git', 'https', 'github.com', 'acme/app'],
    ['https://github.com/acme/app', 'https', 'github.com', 'acme/app'],
    ['https://github.com/acme/app/', 'https', 'github.com', 'acme/app'],
    ['https://GitHub.COM/Acme/App.GIT', 'https', 'github.com', 'Acme/App'],
    ['http://git.local:8080/a/b.git', 'http', 'git.local:8080', 'a/b'],
    ['https://ghe.example.com:443/acme/app.git', 'https', 'ghe.example.com', 'acme/app'],
    ['https://user:fake-pass@github.com/acme/app.git', 'https', 'github.com', 'acme/app'],
    [
      'https://oauth2:fake-tok@gitlab.com/group/sub/app.git',
      'https',
      'gitlab.com',
      'group/sub/app',
    ],
    ['ssh://git@github.com/acme/app.git', 'ssh', 'github.com', 'acme/app'],
    ['ssh://git@github.com:22/acme/app.git', 'ssh', 'github.com', 'acme/app'],
    [
      'ssh://git@bitbucket.example.com:7999/prj/app.git',
      'ssh',
      'bitbucket.example.com:7999',
      'prj/app',
    ],
    ['git+ssh://git@github.com/acme/app.git', 'ssh', 'github.com', 'acme/app'],
    ['ssh+git://git@github.com/acme/app.git', 'ssh', 'github.com', 'acme/app'],
    ['git://github.com/acme/app.git', 'git', 'github.com', 'acme/app'],
    ['git@github.com:acme/app.git', 'ssh', 'github.com', 'acme/app'],
    ['github.com:acme/app.git', 'ssh', 'github.com', 'acme/app'],
    ['git@ssh.dev.azure.com:v3/org/proj/repo', 'ssh', 'ssh.dev.azure.com', 'v3/org/proj/repo'],
    [
      'org@vs-ssh.visualstudio.com:v3/org/proj/repo',
      'ssh',
      'vs-ssh.visualstudio.com',
      'v3/org/proj/repo',
    ],
    ['https://dev.azure.com/org/proj/_git/repo', 'https', 'dev.azure.com', 'org/proj/_git/repo'],
    ['https://host/scm/PRJ/repo.git', 'https', 'host', 'scm/PRJ/repo'],
    ['https://host/a%20b/c.git', 'https', 'host', 'a b/c'],
    ['ssh://git@host/~user/repo.git', 'ssh', 'host', 'repo'],
    ['  https://github.com/acme/app.git \n', 'https', 'github.com', 'acme/app'],
    ['git@[::1]:acme/app.git', 'ssh', '[::1]', 'acme/app'],
    ['https://[2001:db8::1]:8443/acme/app', 'https', '[2001:db8::1]:8443', 'acme/app'],
    ['https://gitea.例え.jp/acme/app', 'https', 'gitea.例え.jp', 'acme/app'],
  ])('%s', (url, scheme, host, path) => {
    expect(parseRemoteUrl(url)).toEqual({ scheme, host, path });
  });

  it.each([
    '',
    '   ',
    '/home/me/repo',
    './repo',
    '../repo',
    'C:\\repos\\app',
    'C:/repos/app',
    'c:',
    'file:///srv/git/app.git',
    'ftp://host/a/b',
    'https://github.com/',
    'https://github.com',
    'https://github.com/.git',
    'https://github.com/a/../b',
    'https://github.com/a/./b',
    'https://github.com/%E0%A4%A',
    'https://github.com/a%00b/c',
    'https://bad host/a/b',
    'https:///a/b',
    'origin',
    'git@host:',
    `https://h/${'a/'.repeat(3000)}x`,
  ])('rejects %j', (url) => {
    expect(parseRemoteUrl(url)).toBeUndefined();
  });

  it('never returns credentials', () => {
    const p = parseRemoteUrl('https://alice:fake-secret-123@github.com/acme/app.git');
    expect(JSON.stringify(p)).not.toContain('fake-secret-123');
    expect(JSON.stringify(p)).not.toContain('alice');
  });
});

describe('repo ids', () => {
  it('generic layout: owner is everything before the name', () => {
    expect(genericRepoId({ host: 'h', path: 'group/sub/app', scheme: 'https' })).toEqual({
      host: 'h',
      owner: 'group/sub',
      name: 'app',
    });
    expect(genericRepoId({ host: 'h', path: 'single', scheme: 'https' })).toBeUndefined();
  });

  it('repoIdOfRemote uses the factory layout when given', () => {
    const factory = {
      parseRemotePath: (i: { host: string; path: string }) =>
        i.path.startsWith('scm/')
          ? { host: i.host, owner: i.path.split('/')[1] ?? '', name: i.path.split('/')[2] ?? '' }
          : undefined,
    };
    expect(repoIdOfRemote('https://bb/scm/PRJ/app.git', factory)).toEqual({
      host: 'bb',
      owner: 'PRJ',
      name: 'app',
    });
    expect(repoIdOfRemote('https://bb/other/app.git', factory)).toBeUndefined();
    expect(repoIdOfRemote('https://bb/o/app.git')).toEqual({ host: 'bb', owner: 'o', name: 'app' });
    expect(repoIdOfRemote('/local/path')).toBeUndefined();
  });

  it('sameRepo ignores case and ports; repoFullName joins', () => {
    expect(
      sameRepo(
        { host: 'Bitbucket.example.com:7999', owner: 'PRJ', name: 'App' },
        { host: 'bitbucket.example.com', owner: 'prj', name: 'app' },
      ),
    ).toBe(true);
    expect(
      sameRepo({ host: 'a', owner: 'o', name: 'n' }, { host: 'b', owner: 'o', name: 'n' }),
    ).toBe(false);
    expect(
      sameRepo({ host: 'a', owner: 'o', name: 'n' }, { host: 'a', owner: 'p', name: 'n' }),
    ).toBe(false);
    expect(repoFullName({ host: 'a', owner: 'g/s', name: 'n' })).toBe('g/s/n');
  });
});
