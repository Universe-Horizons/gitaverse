import { describe, expect, it } from 'vitest';

import { connect } from './__fixtures__/connect.js';
import { FakeBitbucket } from './__fixtures__/fake-bitbucket.js';

import { bitbucketCloudProvider } from './index.js';

describe('bitbucketCloudProvider factory', () => {
  it('describes itself', () => {
    expect(bitbucketCloudProvider).toMatchObject({
      id: 'bitbucketCloud',
      displayName: 'Bitbucket Cloud',
      defaultHosts: ['bitbucket.org'],
    });
  });

  it('claims bitbucket.org hosts only, case-insensitively', () => {
    expect(bitbucketCloudProvider.matches('Bitbucket.org')).toBe(true);
    expect(bitbucketCloudProvider.matches('www.bitbucket.org')).toBe(true);
    for (const h of [
      'bitbucket.example.com',
      'evilbitbucket.org',
      'bitbucket.org.evil',
      'github.com',
      '',
    ]) {
      expect(bitbucketCloudProvider.matches(h), h).toBe(false);
    }
  });

  it('parses owner/name remote paths only', () => {
    const parse = (path: string, host = 'bitbucket.org') =>
      bitbucketCloudProvider.parseRemotePath?.({ host, path, scheme: 'https' });
    expect(parse('acme/app')).toEqual({ host: 'bitbucket.org', owner: 'acme', name: 'app' });
    for (const p of ['acme', 'a/b/c', '', '/app', 'acme/', '../app', 'acme/..', './x']) {
      expect(parse(p), p).toBeUndefined();
    }
  });

  it('offers OAuth endpoints for bitbucket.org without device flow, nothing for other hosts', () => {
    const o = bitbucketCloudProvider.oauth?.('bitbucket.org');
    expect(o?.authorizeUrl).toBe('https://bitbucket.org/site/oauth2/authorize');
    expect(o?.tokenUrl).toBe('https://bitbucket.org/site/oauth2/access_token');
    expect(o?.deviceAuthorizationUrl).toBeUndefined();
    expect(o?.scopes).toContain('pullrequest:write');
    expect(bitbucketCloudProvider.oauth?.('example.com')).toBeUndefined();
  });

  it('creates independent connections', () => {
    const w = new FakeBitbucket();
    const a = connect(w).provider;
    const b = connect(w).provider;
    expect(a).not.toBe(b);
    expect(a.id).toBe('bitbucketCloud');
  });
});
