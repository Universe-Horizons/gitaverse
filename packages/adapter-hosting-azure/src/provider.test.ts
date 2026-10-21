import { describe, expect, it } from 'vitest';

import { AppError, err, ok, secret } from '@git-averse/kernel';

import { fakeToken } from './__fixtures__/fake-azure.js';
import { makeHarness, must, repo } from './__fixtures__/harness.js';

import { azureProvider, createAzureProvider } from './index.js';

const code = (r: { ok: boolean; error?: { code: string } }): string =>
  r.ok ? 'ok' : (r.error?.code ?? '?');

describe('currentUser', () => {
  it('returns the authenticated identity (sign-in name as login)', async () => {
    const h = makeHarness();
    expect(must(await h.provider.currentUser())).toEqual({
      login: 'ada@example.com',
      name: 'Ada Lovelace',
    });
    must(await h.provider.currentUser());
    expect(h.azure.count('GET', /connectionData$/)).toBe(1); // cached per connection
  });

  it('is AuthFailed without a token and with a refused token', async () => {
    const h = makeHarness();
    expect(code(await h.make({ token: null }).currentUser())).toBe('AuthFailed');
    expect(h.http.requests).toHaveLength(0);
    expect(code(await h.make({ token: 'wrong' }).currentUser())).toBe('AuthFailed');
  });

  it('treats the anonymous identity Azure returns for unknown tokens as AuthFailed', async () => {
    const h = makeHarness();
    h.azure.inject(
      (_m, p) => p.endsWith('connectionData'),
      () => ({
        status: 200,
        body: JSON.stringify({
          authenticatedUser: {
            id: '00000000-0000-0000-0000-000000000000',
            descriptor: 'Microsoft.TeamFoundation.Identity;S-1-0-0',
          },
          instanceId: 'x',
        }),
      }),
    );
    expect(code(await h.provider.currentUser())).toBe('AuthFailed');
  });

  it('reports malformed connection data', async () => {
    const h = makeHarness();
    h.azure.inject(
      (_m, p) => p.endsWith('connectionData'),
      () => ({ status: 200, body: '{"authenticatedUser":{"id":"1"}}' }),
    );
    expect(code(await h.provider.currentUser())).toBe('ParseError');
  });

  it('turns the 203 sign-in page and 302 redirects Azure gives for bad PATs into AuthFailed', async () => {
    const h = makeHarness();
    h.azure.signIn = 'html203';
    expect(code(await h.make({ token: 'bad' }).repo(repo))).toBe('AuthFailed');
    h.azure.signIn = 'redirect302';
    expect(code(await h.make({ token: 'bad' }).repo(repo))).toBe('AuthFailed');
  });

  it('propagates a vanished stored token', async () => {
    const h = makeHarness();
    const p = createAzureProvider({
      http: h.http,
      clock: h.clock,
      logger: h.logger,
      host: 'dev.azure.com',
      token: () =>
        Promise.resolve(
          err(AppError.create({ code: 'AuthFailed', message: { key: 'k', fallback: 'gone' } })),
        ),
    });
    expect(code(await p.repo(repo))).toBe('AuthFailed');
    expect(h.http.requests).toHaveLength(0);
  });
});

describe('authentication headers', () => {
  it('sends PATs as Basic and Entra tokens as Bearer, anonymous requests without credentials', async () => {
    const h = makeHarness();
    await h.provider.repo(repo);
    expect(h.azure.log[0]?.headers['authorization']).toBe(`Basic ${btoa(`:${fakeToken}`)}`);
    const jwt = 'eyJhbGciOiJSUzI1NiJ9.eyJzdWIiOiIxIn0.c2ln';
    h.azure.token = jwt;
    must(await h.make({ token: jwt }).repo(repo));
    expect(h.azure.log.at(-1)?.headers['authorization']).toBe(`Bearer ${jwt}`);
    h.azure.publicReads = true;
    must(await h.make({ token: null }).repo(repo));
    expect(h.azure.log.at(-1)?.headers).not.toHaveProperty('authorization');
  });

  it('refreshes the token on every request', async () => {
    const h = makeHarness();
    let n = 0;
    const tokens = ['first', 'second'];
    const p = createAzureProvider({
      http: h.http,
      clock: h.clock,
      logger: h.logger,
      host: 'dev.azure.com',
      token: () => Promise.resolve(ok(secret(tokens[n++] ?? 'last'))),
    });
    h.azure.token = 'second';
    await p.repo(repo);
    must(await p.repo(repo));
    expect(h.azure.log.map((l) => l.headers['authorization'])).toEqual([
      `Basic ${btoa(':first')}`,
      `Basic ${btoa(':second')}`,
    ]);
  });

  it('never exposes the token in errors or logs', async () => {
    const h = makeHarness();
    const r = await h.make({ token: 'super-secret-pat-123' }).repo(repo);
    expect(JSON.stringify(r) + JSON.stringify(h.logger.records)).not.toMatch(
      /super-secret-pat-123|c3VwZXItc2VjcmV0/,
    );
  });
});

describe('matches and self-hosted servers', () => {
  it('serves the host it was created for and every SaaS spelling for dev.azure.com', () => {
    const h = makeHarness();
    for (const host of [
      'dev.azure.com',
      'DEV.AZURE.COM',
      'ssh.dev.azure.com',
      'acme.visualstudio.com',
    ])
      expect(h.provider.matches(host)).toBe(true);
    for (const host of ['github.com', 'tfs.example.com', 'no-such-host.invalid'])
      expect(h.provider.matches(host)).toBe(false);
    expect(h.provider.id).toBe('azure');
  });

  it('a server connection matches only its own host', () => {
    const h = makeHarness();
    const server = h.make({
      host: 'tfs.example.com:8443',
      baseUrl: 'https://tfs.example.com:8443/tfs',
    });
    expect(server.matches('TFS.example.com:8443')).toBe(true);
    expect(server.matches('dev.azure.com')).toBe(false);
  });

  it('uses the base URL as API root and ids with the server host', async () => {
    const h = makeHarness();
    h.http.route(
      (r) => r.url.startsWith('https://tfs.example.com/tfs/'),
      (r) =>
        h.azure.handler({
          ...r,
          url: r.url.replace('https://tfs.example.com/tfs', 'https://dev.azure.com'),
        }),
    );
    const server = h.make({ host: 'tfs.example.com', baseUrl: 'https://tfs.example.com/tfs' });
    const r = must(await server.repo({ host: 'tfs.example.com', owner: 'acme/Web', name: 'app' }));
    expect(
      h.http.requests
        .at(-1)
        ?.url.startsWith('https://tfs.example.com/tfs/acme/Web/_apis/git/repositories/app'),
    ).toBe(true);
    expect(r.id.host).toBe('tfs.example.com');
    expect(r.webUrl).toBe('https://dev.azure.com/acme/Web/_git/app'); // the server states its own web URL
  });
});

describe('uploadSshKey', () => {
  it('is Unsupported and says which feature', async () => {
    const h = makeHarness();
    const r = await h.provider.uploadSshKey('laptop', 'ssh-ed25519 AAAA');
    expect(code(r)).toBe('Unsupported');
    expect(!r.ok && r.error.details['feature']).toBe('uploadSshKey');
    expect(h.http.requests).toHaveLength(0);
  });
});

describe('call options', () => {
  it('passes the signal on, so an abort during the request is Cancelled', async () => {
    const h = makeHarness();
    const ac = new AbortController();
    h.azure.inject(
      () => true,
      () => {
        ac.abort();
        return undefined;
      },
    );
    expect(code(await h.provider.repo(repo, { signal: ac.signal }))).toBe('Cancelled');
  });

  it('reports Timeout when the deadline passes', async () => {
    const h = makeHarness();
    // ImmediateClock fires the deadline timer on the next microtask, before the request completes.
    h.http.route(
      () => true,
      () => new Promise(() => undefined) as never,
    );
    const r = await h.provider.repo(repo, { timeoutMs: 5 }).catch(() => undefined);
    expect(r === undefined || code(r) === 'Timeout').toBe(true);
  });
});

describe('azureProvider factory', () => {
  it('describes the provider', () => {
    expect(azureProvider).toMatchObject({ id: 'azure', displayName: 'Azure DevOps' });
    expect(azureProvider.defaultHosts).toContain('dev.azure.com');
    expect(azureProvider.matches('dev.azure.com')).toBe(true);
    expect(azureProvider.matches('github.com')).toBe(false);
  });

  it('parses remote paths', () => {
    expect(
      azureProvider.parseRemotePath?.({
        host: 'dev.azure.com',
        path: 'acme/Web/_git/app',
        scheme: 'https',
      }),
    ).toEqual({ host: 'dev.azure.com', owner: 'acme/Web', name: 'app' });
  });

  it('offers Entra ID OAuth with PKCE and device flow for the SaaS only', () => {
    const o = azureProvider.oauth?.('dev.azure.com');
    expect(o).toMatchObject({ pkce: true });
    expect(o?.scopes).toEqual(['499b84ac-1321-427f-aa17-267ca6975798/.default', 'offline_access']);
    expect(o?.authorizeUrl).toMatch(/^https:\/\/login\.microsoftonline\.com\//);
    expect(o?.deviceAuthorizationUrl).toMatch(/devicecode$/);
    expect(azureProvider.oauth?.('tfs.example.com')).toBeUndefined();
    expect(azureProvider.oauth?.('dev.azure.com', 'https://tfs.example.com/tfs')).toBeUndefined();
  });

  it('creates a provider from a context', () => {
    const h = makeHarness();
    const p = azureProvider.create({
      http: h.http,
      clock: h.clock,
      logger: h.logger,
      host: 'dev.azure.com',
      token: () => Promise.resolve(ok(null)),
    });
    expect(p.id).toBe('azure');
  });
});
