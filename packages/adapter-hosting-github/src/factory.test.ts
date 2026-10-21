import { describe, expect, it } from 'vitest';

import { ok, secret } from '@git-averse/kernel';
import { FakeClock, RecordingLogger } from '@git-averse/testing';

import { ScriptedHttp, json } from './__fixtures__/scripted-http.js';
import { githubProvider, githubScopes } from './factory.js';
import { GithubProvider } from './provider.js';

import * as api from './index.js';

describe('githubProvider factory', () => {
  it('describes itself', () => {
    expect(githubProvider.id).toBe('github');
    expect(githubProvider.displayName).toBe('GitHub');
    expect(githubProvider.defaultHosts).toEqual(['github.com']);
  });

  it('matches SaaS hosts without an account, not arbitrary or self-hosted ones', () => {
    for (const h of ['github.com', 'GITHUB.COM', 'www.github.com', 'octocorp.ghe.com'])
      expect(githubProvider.matches(h)).toBe(true);
    for (const h of [
      'gitlab.com',
      'ghe.example.com',
      'github.com.evil.example',
      'notgithub.com',
      '',
    ])
      expect(githubProvider.matches(h)).toBe(false);
  });

  it('OAuth endpoints: github.com, GHES with and without baseUrl, GHE cloud; invalid config gives none', () => {
    const dot = githubProvider.oauth?.('github.com');
    expect(dot).toEqual({
      authorizeUrl: 'https://github.com/login/oauth/authorize',
      tokenUrl: 'https://github.com/login/oauth/access_token',
      deviceAuthorizationUrl: 'https://github.com/login/device/code',
      scopes: githubScopes,
      pkce: true,
    });
    expect(githubProvider.oauth?.('ghe.example.com')?.authorizeUrl).toBe(
      'https://ghe.example.com/login/oauth/authorize',
    );
    expect(
      githubProvider.oauth?.('ghe.example.com', 'https://ghe.example.com/api/v3')?.tokenUrl,
    ).toBe('https://ghe.example.com/login/oauth/access_token');
    expect(githubProvider.oauth?.('x.ghe.com')?.deviceAuthorizationUrl).toBe(
      'https://x.ghe.com/login/device/code',
    );
    expect(githubProvider.oauth?.('ghe.example.com', 'ftp://nope')).toBeUndefined();
  });

  it('requests the scopes pull requests, organisations and SSH key upload need', () => {
    expect(githubScopes).toEqual(['repo', 'read:org', 'write:public_key']);
  });

  it('create builds a GithubProvider; an invalid baseUrl fails lazily with InvalidArgument and no request', async () => {
    const http = new ScriptedHttp([]);
    const p = githubProvider.create({
      http,
      clock: new FakeClock(),
      logger: new RecordingLogger(),
      host: 'ghe.example.com',
      baseUrl: 'gopher://x',
      token: async () => ok(secret('ghp_FAKEfactorytoken000000000000000000')),
    });
    expect(p).toBeInstanceOf(GithubProvider);
    const r = await p.currentUser();
    expect(r.ok).toBe(false);
    if (!r.ok) expect(r.error.code).toBe('InvalidArgument');
    expect(http.requests).toHaveLength(0);
  });

  it('a created provider talks to the configured base', async () => {
    const http = new ScriptedHttp([json(200, { login: 'octocat' })]);
    const p = githubProvider.create({
      http,
      clock: new FakeClock(),
      logger: new RecordingLogger(),
      host: 'ghe.example.com',
      baseUrl: 'https://ghe.example.com/git',
      token: async () => ok(secret('ghp_FAKEfactorytoken000000000000000000')),
    });
    await p.currentUser();
    expect(http.requests[0]?.url).toBe('https://ghe.example.com/git/api/v3/user');
  });

  it('exports the documented public API', () => {
    expect(Object.keys(api).sort()).toEqual([
      'GithubProvider',
      'githubProvider',
      'githubScopes',
      'resolveEndpoints',
    ]);
  });
});
