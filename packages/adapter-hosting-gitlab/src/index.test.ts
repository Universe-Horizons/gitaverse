import { describe, expect, it } from 'vitest';

import { harness, json } from './__fixtures__/harness.js';

import {
  createGitlabProvider,
  gitlabOAuth,
  gitlabProvider,
  parseGitlabRemotePath,
} from './index.js';

describe('gitlabProvider factory', () => {
  it('identifies itself and serves gitlab.com without configuration', () => {
    expect(gitlabProvider.id).toBe('gitlab');
    expect(gitlabProvider.displayName).toBe('GitLab');
    expect(gitlabProvider.defaultHosts).toEqual(['gitlab.com']);
    expect(gitlabProvider.matches('gitlab.com')).toBe(true);
    expect(gitlabProvider.matches('GitLab.com:443')).toBe(true);
    expect(gitlabProvider.matches('gitlab.example.com')).toBe(false);
    expect(gitlabProvider.matches('notgitlab.com')).toBe(false);
  });

  it('create returns a connection named gitlab for the given host only', () => {
    const h = harness({ host: 'Git.Corp' });
    expect(h.provider.id).toBe('gitlab');
    expect(h.provider.matches('git.corp')).toBe(true);
    expect(h.provider.matches('gitlab.com')).toBe(false);
  });

  it('options override the retry policy', async () => {
    const h = harness({ retry: { maxAttempts: 1 } });
    h.route('GET', 'user', json(503, {}));
    await h.provider.currentUser();
    expect(h.http.requests).toHaveLength(1);
    expect(createGitlabProvider({ retry: { maxAttempts: 5 } }).id).toBe('gitlab');
  });
});

describe('OAuth endpoints', () => {
  it('gitlab.com defaults', () => {
    expect(gitlabOAuth('gitlab.com')).toEqual({
      authorizeUrl: 'https://gitlab.com/oauth/authorize',
      tokenUrl: 'https://gitlab.com/oauth/token',
      deviceAuthorizationUrl: 'https://gitlab.com/oauth/authorize_device',
      scopes: ['api'],
      pkce: true,
    });
    expect(gitlabProvider.oauth?.('gitlab.com')?.pkce).toBe(true);
  });

  it('self-managed follows the base URL, including a relative root and an API URL', () => {
    expect(gitlabOAuth('git.corp', 'https://git.corp/gitlab/')?.tokenUrl).toBe(
      'https://git.corp/gitlab/oauth/token',
    );
    expect(gitlabOAuth('git.corp', 'https://git.corp/api/v4')?.authorizeUrl).toBe(
      'https://git.corp/oauth/authorize',
    );
    expect(gitlabOAuth('git.corp:8443')?.authorizeUrl).toBe(
      'https://git.corp:8443/oauth/authorize',
    );
  });

  it('invalid hosts and base URLs have no OAuth', () => {
    expect(gitlabOAuth('bad host')).toBeUndefined();
    expect(gitlabOAuth('h', 'ftp://x')).toBeUndefined();
    expect(gitlabOAuth('h', 'https://u:p@x')).toBeUndefined();
  });
});

describe('parseRemotePath', () => {
  const at = (path: string) => parseGitlabRemotePath({ host: 'gitlab.com', path, scheme: 'https' });
  it('keeps subgroups in the owner', () => {
    expect(at('acme/app')).toEqual({ host: 'gitlab.com', owner: 'acme', name: 'app' });
    expect(at('acme/platform/team/app')).toEqual({
      host: 'gitlab.com',
      owner: 'acme/platform/team',
      name: 'app',
    });
  });
  it('rejects paths that are no repository', () => {
    for (const p of ['', 'solo', 'a//b', '../b', 'a/./b', 'a/..']) expect(at(p)).toBeUndefined();
  });
  it('is the factory layout', () => {
    expect(
      gitlabProvider.parseRemotePath?.({ host: 'h', path: 'a/b/c', scheme: 'ssh' })?.owner,
    ).toBe('a/b');
  });
});
