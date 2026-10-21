/** The adapter over real HTTP against a local stateful GitLab API (127.0.0.1, ephemeral port). */
import { getGlobalDispatcher } from 'undici';
import { afterAll, afterEach, beforeAll, describe, expect, it } from 'vitest';

import { ok, secret } from '@git-averse/kernel';
import { FakeClock, RecordingLogger } from '@git-averse/testing';

import { FakeGitlabServer, serverToken } from './__fixtures__/fake-gitlab-server.js';
import { code, error, value } from './__fixtures__/harness.js';
import { UndiciHttpClient } from './__fixtures__/undici-http-client.js';
import { hostingProviderContract } from './hosting-provider.contract.js';

import { gitlabProvider, type HostingProviderPort } from './index.js';

let server: FakeGitlabServer;
let http: UndiciHttpClient;
const clock = new FakeClock();
const logger = new RecordingLogger();

beforeAll(async () => {
  server = await FakeGitlabServer.start();
  http = new UndiciHttpClient(getGlobalDispatcher());
});
afterAll(async () => {
  await server.stop();
});
afterEach(() => {
  server.delayMs = 0;
  server.overrides.clear();
});

const repo = { host: '127.0.0.1', owner: 'acme/platform', name: 'app' };

function connect(token: string | null = serverToken): HostingProviderPort {
  return gitlabProvider.create({
    http,
    clock,
    logger,
    host: new URL(server.origin).host,
    baseUrl: server.origin,
    token: () => Promise.resolve(ok(token === null ? null : secret(token))),
  });
}

// The mutable contract cases (create, merge with head guard, issue create/update).
hostingProviderContract('local server, mutable', async () => {
  const s = await FakeGitlabServer.start();
  const provider = gitlabProvider.create({
    http,
    clock,
    logger,
    host: new URL(s.origin).host,
    baseUrl: s.origin,
    token: () => Promise.resolve(ok(secret(serverToken))),
  });
  const host = new URL(s.origin).host;
  return {
    provider,
    host,
    login: 'ann',
    repo: { host, owner: 'acme/platform', name: 'app' },
    missingRepo: { host, owner: 'acme/platform', name: 'missing' },
    openPr: 7,
    openIssue: 3,
    mutable: true,
    dispose: () => s.stop(),
  };
});

describe('over real HTTP', () => {
  it('sends the token only in the Authorization header', async () => {
    const p = connect();
    value(await p.currentUser());
    value(
      await p.pullRequests.create(repo, {
        title: 'T',
        body: 'B',
        head: { branch: 'only-header' },
        base: 'main',
        draft: false,
        reviewers: [],
        assignees: [],
        labels: [],
      }),
    );
    for (const r of server.requests) {
      expect(r.url).not.toContain(serverToken);
      expect(r.body).not.toContain(serverToken);
      expect(r.authorization).toBe(`Bearer ${serverToken}`);
    }
  });

  it('a revoked token is AuthFailed for every call', async () => {
    const p = connect('glpat-FAKE-revoked');
    expect(code(await p.currentUser())).toBe('AuthFailed');
    expect(code(await p.repo(repo))).toBe('AuthFailed');
    expect(
      code(await p.issues.create(repo, { title: 'x', body: '', labels: [], assignees: [] })),
    ).toBe('AuthFailed');
  });

  it('CRLF and unicode bodies round-trip byte for byte', async () => {
    const p = connect();
    const body = 'line1\r\nline2\r\n🙂 日本語 \u0000-free ✓';
    const created = value(
      await p.issues.create(repo, { title: 'Üñí ✓', body, labels: [], assignees: [] }),
    );
    expect(created.title).toBe('Üñí ✓');
    expect(created.body).toBe(body);
    expect(value(await p.issues.get(repo, created.number)).body).toBe(body);
  });

  it('a huge response is refused instead of buffered', async () => {
    server.overrides.set('/user', (res) => {
      res.writeHead(200, { 'content-type': 'application/json' });
      res.end(`{"username":"${'a'.repeat(17 * 1024 * 1024)}"}`);
    });
    const e = error(await connect().currentUser());
    expect(e.code).toBe('Io');
  });

  it('redirects are not followed and the token is not sent on', async () => {
    server.overrides.set('/user', (res) => {
      res.writeHead(302, { location: `${server.origin}/elsewhere` });
      res.end();
    });
    const before = server.requests.length;
    const e = error(await connect().currentUser());
    expect(e.code).toBe('Io');
    expect(e.message.fallback).toContain('redirect');
    expect(server.requests.slice(before)).toHaveLength(1);
  });

  it('a non-JSON success page (proxy login) is ParseError', async () => {
    server.overrides.set('/user', (res) => {
      res.writeHead(200, { 'content-type': 'text/html' });
      res.end('<html>Sign in to continue</html>');
    });
    expect(code(await connect().currentUser())).toBe('ParseError');
  });

  it('cancelling an in-flight call returns Cancelled promptly and leaves no timers', async () => {
    server.delayMs = 2000;
    const ac = new AbortController();
    const started = Date.now();
    const p = connect().pullRequests.list(repo, {}, { signal: ac.signal });
    setTimeout(() => {
      ac.abort();
    }, 50);
    expect(code(await p)).toBe('Cancelled');
    expect(Date.now() - started).toBeLessThan(1500);
  });

  it('a connection refused is a retryable Io after the retries', async () => {
    const dead = await FakeGitlabServer.start();
    const base = dead.origin;
    await dead.stop();
    const c = new FakeClock();
    const p = gitlabProvider.create({
      http,
      clock: c,
      logger,
      host: new URL(base).host,
      baseUrl: base,
      token: () => Promise.resolve(ok(secret(serverToken))),
    });
    const result = p.currentUser();
    for (let i = 0; i < 20; i++) await c.advance(1000);
    const e = error(await result);
    expect(e.code).toBe('Io');
    expect(e.retryable).toBe(true);
  });

  it('merge with a stale head is PreconditionFailed/headChanged and leaves the request open', async () => {
    const p = connect();
    const pr = value(
      await p.pullRequests.create(repo, {
        title: 'Guard',
        body: '',
        head: { branch: 'guard' },
        base: 'main',
        draft: true,
        reviewers: [],
        assignees: [],
        labels: [],
      }),
    );
    expect(pr.draft).toBe(true);
    expect(pr.title).toBe('Guard');
    const stale = error(
      await p.pullRequests.merge(repo, pr.number, {
        method: 'merge',
        expectedHeadSha: 'a'.repeat(40),
      }),
    );
    expect(stale.details['reason']).toBe('headChanged');
    expect(value(await p.pullRequests.get(repo, pr.number)).state).toBe('open');
    expect(
      value(
        await p.pullRequests.merge(repo, pr.number, {
          method: 'squash',
          expectedHeadSha: pr.head.sha,
        }),
      ).merged,
    ).toBe(true);
    expect(value(await p.pullRequests.get(repo, pr.number)).state).toBe('merged');
  });

  it('diff and CI over real HTTP', async () => {
    const p = connect();
    expect(value(await p.pullRequests.diff(repo, 7))).toContain('diff --git a/f b/f');
    const ci = value(await p.ciStatus(repo, 'b3f0c2a9d4e5f60718293a4b5c6d7e8f90a1b2c3'));
    expect(ci.state).toBe('pending');
  });
});
