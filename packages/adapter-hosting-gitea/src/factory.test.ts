import { describe, expect, it } from 'vitest';

import { ok } from '@git-averse/kernel';
import { FakeClock, FakeHttpClient, RecordingLogger } from '@git-averse/testing';

import { GiteaProvider } from './provider.js';

import { giteaProvider } from './index.js';

describe('giteaProvider factory', () => {
  it('has a stable id and display name; SaaS host is Codeberg only', () => {
    expect(giteaProvider.id).toBe('gitea');
    expect(giteaProvider.displayName).toMatch(/Gitea/);
    expect(giteaProvider.defaultHosts).toEqual(['codeberg.org']);
  });

  it('matches only its default hosts without an account', () => {
    expect(giteaProvider.matches('codeberg.org')).toBe(true);
    expect(giteaProvider.matches('CODEBERG.ORG.')).toBe(true);
    expect(giteaProvider.matches('git.example.test')).toBe(false);
    expect(giteaProvider.matches('github.com')).toBe(false);
    expect(giteaProvider.matches('')).toBe(false);
  });

  it('parses owner/name remote paths and refuses other layouts', () => {
    const parse = (path: string, host = 'Git.Example.test') =>
      giteaProvider.parseRemotePath?.({ host, path, scheme: 'https' });
    expect(parse('acme/app')).toEqual({ host: 'git.example.test', owner: 'acme', name: 'app' });
    expect(parse('/acme/app/')).toEqual({ host: 'git.example.test', owner: 'acme', name: 'app' });
    expect(parse('acme/.profile')?.name).toBe('.profile');
    // A sub-path installation (`https://host/gitea/acme/app.git`): the last two segments.
    expect(parse('gitea/acme/app')).toEqual({
      host: 'git.example.test',
      owner: 'acme',
      name: 'app',
    });
    for (const bad of ['', 'acme', '../x', 'a/..', 'a b/c', 'é/x', 'a/b c', '../a/b', 'x y/a/b'])
      expect(parse(bad)).toBeUndefined();
  });

  it('offers authorization-code OAuth with PKCE (no device flow) per host and base URL', () => {
    const o = giteaProvider.oauth?.('git.example.test');
    expect(o).toMatchObject({
      authorizeUrl: 'https://git.example.test/login/oauth/authorize',
      tokenUrl: 'https://git.example.test/login/oauth/access_token',
      pkce: true,
    });
    expect(o?.deviceAuthorizationUrl).toBeUndefined();
    expect(o?.scopes.length).toBeGreaterThan(0);
    expect(giteaProvider.oauth?.('h', 'https://x.test/gitea/api/v1')?.authorizeUrl).toBe(
      'https://x.test/gitea/login/oauth/authorize',
    );
    expect(giteaProvider.oauth?.('', undefined)).toBeUndefined();
    expect(giteaProvider.oauth?.('h', 'ftp://x')).toBeUndefined();
  });

  it('creates a connection that serves the context host', () => {
    const port = giteaProvider.create({
      http: new FakeHttpClient(),
      clock: new FakeClock(),
      logger: new RecordingLogger(),
      host: 'git.example.test',
      token: () => Promise.resolve(ok(null)),
    });
    expect(port).toBeInstanceOf(GiteaProvider);
    expect(port.id).toBe('gitea');
    expect(port.matches('git.example.test')).toBe(true);
  });

  it('a custom id (e.g. forgejo) can be set on a direct instance', () => {
    const p = new GiteaProvider(
      {
        http: new FakeHttpClient(),
        clock: new FakeClock(),
        logger: new RecordingLogger(),
        host: 'x.test',
        token: () => Promise.resolve(ok(null)),
      },
      { id: 'forgejo' },
    );
    expect(p.id).toBe('forgejo');
  });
});
