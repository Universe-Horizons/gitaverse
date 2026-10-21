/**
 * Integration over a real socket: a local HTTP server bound to 127.0.0.1 (ephemeral port) mimics a
 * Data Center installation under a `/stash` context path; the provider talks to it through undici.
 */
import { createServer, type IncomingMessage, type Server, type ServerResponse } from 'node:http';
import type { AddressInfo } from 'node:net';

import { Agent } from 'undici';
import { afterAll, beforeAll, describe, expect, it } from 'vitest';

import { ok, secret } from '@git-averse/kernel';
import { FakeClock, RecordingLogger } from '@git-averse/testing';

import { undiciHttpClient } from './__fixtures__/undici-http.js';
import { createBitbucketDcProvider } from './factory.js';

const seen: { method: string; url: string; auth: string | undefined }[] = [];
let server: Server;
let base: string;
let stallMs = 0;

function handler(req: IncomingMessage, res: ServerResponse): void {
  seen.push({ method: req.method ?? '', url: req.url ?? '', auth: req.headers.authorization });
  const url = new URL(req.url ?? '/', 'http://x');
  const send = (status: number, body: string, headers: Record<string, string> = {}): void => {
    res.writeHead(status, { 'content-type': 'application/json', ...headers });
    res.end(body);
  };
  if (url.pathname === '/stash/plugins/servlet/applinks/whoami') {
    send(200, 'ann', { 'x-ausername': 'ann' });
    return;
  }
  if (url.pathname === '/stash/rest/api/1.0/users/ann') {
    send(200, JSON.stringify({ name: 'ann', slug: 'ann', displayName: 'Ann' }));
    return;
  }
  if (url.pathname === '/stash/rest/api/1.0/projects/PRJ/repos/app') {
    send(200, JSON.stringify({ slug: 'app', project: { key: 'PRJ' }, public: false }));
    return;
  }
  if (url.pathname === '/stash/rest/api/1.0/projects/PRJ/repos/app/branches/default') {
    send(200, JSON.stringify({ displayId: 'trunk' }));
    return;
  }
  if (url.pathname === '/stash/rest/api/1.0/projects/PRJ/repos/slow') {
    setTimeout(() => {
      send(200, '{}');
    }, stallMs);
    return;
  }
  if (url.pathname === '/stash/rest/api/1.0/projects/PRJ/repos/moved') {
    send(302, '', { location: `${base}/stash/login` });
    return;
  }
  send(404, JSON.stringify({ errors: [{ message: 'nope', exceptionName: 'x.NoSuch' }] }));
}

beforeAll(async () => {
  server = createServer(handler);
  await new Promise<void>((resolve) => server.listen(0, '127.0.0.1', resolve));
  base = `http://127.0.0.1:${(server.address() as AddressInfo).port}`;
});

afterAll(async () => {
  server.closeAllConnections();
  await new Promise<void>((resolve) =>
    server.close(() => {
      resolve();
    }),
  );
});

function provider() {
  return createBitbucketDcProvider({ maxAttempts: 1 }).create({
    http: undiciHttpClient(new Agent()),
    clock: new FakeClock(),
    logger: new RecordingLogger(),
    host: '127.0.0.1',
    baseUrl: `${base}/stash`,
    token: () => Promise.resolve(ok(secret('fake-socket-token'))),
  });
}

describe('provider over a real socket under /stash', () => {
  it('reads the current user and a repository through the context path', async () => {
    const p = provider();
    const me = await p.currentUser();
    expect(me.ok && me.value.login).toBe('ann');
    const repo = await p.repo({ host: '127.0.0.1', owner: 'PRJ', name: 'app' });
    expect(repo.ok && repo.value.defaultBranch).toBe('trunk');
    expect(seen.every((s) => s.url.startsWith('/stash/'))).toBe(true);
    expect(seen.every((s) => s.auth === 'Bearer fake-socket-token')).toBe(true);
  });

  it('maps a 404 body to NotFound', async () => {
    const r = await provider().repo({ host: '127.0.0.1', owner: 'PRJ', name: 'missing' });
    expect(r.ok).toBe(false);
    if (!r.ok) expect(r.error.code).toBe('NotFound');
  });

  it('does not follow redirects (login redirect is AuthFailed)', async () => {
    const before = seen.length;
    const r = await provider().repo({ host: '127.0.0.1', owner: 'PRJ', name: 'moved' });
    expect(r.ok).toBe(false);
    if (!r.ok) expect(r.error.code).toBe('AuthFailed');
    expect(seen.length - before).toBe(1);
  });

  it('a timeout is Timeout and an abort is Cancelled', async () => {
    stallMs = 500;
    const p = provider();
    const t = await p.repo({ host: '127.0.0.1', owner: 'PRJ', name: 'slow' }, { timeoutMs: 50 });
    expect(t.ok).toBe(false);
    if (!t.ok) expect(t.error.code).toBe('Timeout');
    const ac = new AbortController();
    const pending = p.repo(
      { host: '127.0.0.1', owner: 'PRJ', name: 'slow' },
      { signal: ac.signal },
    );
    setTimeout(() => {
      ac.abort();
    }, 20);
    const c = await pending;
    expect(c.ok).toBe(false);
    if (!c.ok) expect(c.error.code).toBe('Cancelled');
  });

  it('a refused connection is a retryable Io error', async () => {
    const dead = createServer();
    await new Promise<void>((resolve) => dead.listen(0, '127.0.0.1', resolve));
    const port = (dead.address() as AddressInfo).port;
    await new Promise<void>((resolve) =>
      dead.close(() => {
        resolve();
      }),
    );
    const p = createBitbucketDcProvider({ maxAttempts: 1 }).create({
      http: undiciHttpClient(new Agent()),
      clock: new FakeClock(),
      logger: new RecordingLogger(),
      host: '127.0.0.1',
      baseUrl: `http://127.0.0.1:${port}`,
      token: () => Promise.resolve(ok(null)),
    });
    const r = await p.repo({ host: '127.0.0.1', owner: 'PRJ', name: 'app' });
    expect(r.ok).toBe(false);
    if (!r.ok) {
      expect(r.error.code).toBe('Io');
      expect(r.error.retryable).toBe(true);
    }
  });
});
