/**
 * Integration: the shared HostingProviderPort contract through a real HTTP stack (undici) against
 * (a) undici's MockAgent serving the recorded-shape fixtures of `FakeAzure` for the Azure SaaS
 * hosts, and (b) a real loopback server (`127.0.0.1`, ephemeral port) as a self-hosted server.
 * No external service is contacted: the MockAgent refuses network connections.
 */
import { createServer, type IncomingMessage, type Server, type ServerResponse } from 'node:http';
import type { AddressInfo, Socket } from 'node:net';

import { MockAgent } from 'undici';
import { afterAll, beforeAll, describe, expect, it } from 'vitest';

import { ok, secret } from '@git-averse/kernel';
import type { HttpRequest } from '@git-averse/ports';
import { RecordingLogger } from '@git-averse/testing';

import { FakeAzure, fakeToken } from './__fixtures__/fake-azure.js';
import { ImmediateClock, fastRetry, repo } from './__fixtures__/harness.js';
import { undiciHttpClient } from './__fixtures__/undici-http.js';
import { hostingProviderContract } from './hosting-provider.contract.js';
import type { HostingProviderPort } from './hosting-types.js';
import { createAzureProvider } from './provider.js';

function provider(
  http: ReturnType<typeof undiciHttpClient>,
  host: string,
  token: string | null,
  baseUrl?: string,
): HostingProviderPort {
  return createAzureProvider(
    {
      http,
      clock: new ImmediateClock(),
      logger: new RecordingLogger(),
      host,
      ...(baseUrl === undefined ? {} : { baseUrl }),
      token: () => Promise.resolve(ok(token === null ? null : secret(token))),
    },
    { retry: fastRetry },
  );
}

/** A MockAgent whose Azure origins answer from `azure`. */
function mockAgent(azure: FakeAzure): MockAgent {
  const agent = new MockAgent();
  agent.disableNetConnect();
  for (const origin of [
    'https://dev.azure.com',
    'https://vssps.dev.azure.com',
    'https://app.vssps.visualstudio.com',
  ]) {
    agent
      .get(origin)
      .intercept({ path: () => true, method: () => true })
      .reply((opts) => {
        const req: HttpRequest = {
          method: opts.method as HttpRequest['method'], // MockAgent passes the verb the client used
          url: `${origin}${opts.path}`,
          headers: Object.fromEntries(Object.entries(opts.headers as Record<string, string>)),
          ...(typeof opts.body === 'string' ? { body: opts.body } : {}),
        };
        const res = azure.handler(req);
        return {
          statusCode: res.status,
          data: typeof res.body === 'string' ? res.body : '',
          responseOptions: { headers: res.headers ?? {} },
        };
      })
      .persist();
  }
  return agent;
}

hostingProviderContract('azure over undici MockAgent (SaaS hosts)', async () => {
  const azure = new FakeAzure();
  const agent = mockAgent(azure);
  const http = undiciHttpClient(agent);
  const limited = new FakeAzure();
  const limitedAgent = mockAgent(limited);
  limited.inject(
    () => true,
    () => ({ status: 429, headers: { 'retry-after': '60' }, body: '{"message":"TF400733"}' }),
    false,
  );
  return {
    provider: provider(http, 'dev.azure.com', fakeToken),
    anonymous: provider(http, 'dev.azure.com', null),
    badToken: provider(http, 'dev.azure.com', 'wrong'),
    rateLimited: provider(undiciHttpClient(limitedAgent), 'dev.azure.com', fakeToken),
    host: 'dev.azure.com',
    login: 'ada@example.com',
    repo,
    missingRepo: { ...repo, name: 'ghost' },
    openPr: 7,
    openIssue: 12,
    mutable: true,
    dispose: async () => {
      await agent.close();
      await limitedAgent.close();
    },
  };
});

describe('loopback server (Azure DevOps Server style)', () => {
  let server: Server;
  let azure: FakeAzure;
  let base: string;
  const sockets = new Set<Socket>();
  /** Per-test behaviour hooks of the loopback server. */
  let hook: ((req: IncomingMessage, res: ServerResponse) => boolean) | undefined;

  beforeAll(async () => {
    azure = new FakeAzure();
    server = createServer((req, res) => {
      if (hook?.(req, res) === true) return;
      const chunks: Buffer[] = [];
      req.on('data', (c: Buffer) => chunks.push(c));
      req.on('end', () => {
        const headers: Record<string, string> = {};
        for (const [k, v] of Object.entries(req.headers))
          headers[k] = Array.isArray(v) ? v.join(', ') : (v ?? '');
        const out = azure.handler({
          method: (req.method ?? 'GET') as HttpRequest['method'],
          url: `http://127.0.0.1${req.url ?? '/'}`,
          headers,
          ...(chunks.length === 0 ? {} : { body: Buffer.concat(chunks).toString('utf8') }),
        });
        res.writeHead(out.status, out.headers ?? {});
        res.end(typeof out.body === 'string' ? out.body : undefined);
      });
    });
    server.on('connection', (s) => {
      sockets.add(s);
      s.on('close', () => sockets.delete(s));
    });
    await new Promise<void>((resolve) => server.listen(0, '127.0.0.1', resolve));
    base = `http://127.0.0.1:${(server.address() as AddressInfo).port}`; // listening on a TCP port
  });

  afterAll(async () => {
    for (const s of sockets) s.destroy();
    await new Promise<void>((resolve) =>
      server.close(() => {
        resolve();
      }),
    );
  });

  const make = (token: string | null = fakeToken) =>
    provider(undiciHttpClient(), new URL(base).host, token, base);

  hostingProviderContract('azure over a real loopback server', async () => {
    azure = new FakeAzure();
    hook = undefined;
    const host = new URL(base).host;
    return {
      provider: make(),
      anonymous: make(null),
      badToken: make('wrong'),
      host,
      login: 'ada@example.com',
      repo: { host, owner: 'acme/Web', name: 'app' },
      missingRepo: { host, owner: 'acme/Web', name: 'ghost' },
      openPr: 7,
      openIssue: 12,
      mutable: true,
    };
  });

  const loopRepo = (): { host: string; owner: string; name: string } => ({
    host: new URL(base).host,
    owner: 'acme/Web',
    name: 'app',
  });

  it('retries a transient 503 over the wire and then succeeds', async () => {
    azure = new FakeAzure();
    let n = 0;
    hook = (_req, res) => {
      if (++n > 2) return false;
      res.writeHead(503, { 'content-type': 'application/json' });
      res.end('{"message":"busy"}');
      return true;
    };
    const r = await make().repo(loopRepo());
    expect(r.ok).toBe(true);
    expect(n).toBe(3);
    hook = undefined;
  });

  it('honours Retry-After on 429 over the wire', async () => {
    azure = new FakeAzure();
    let n = 0;
    hook = (_req, res) => {
      if (++n > 1) return false;
      res.writeHead(429, { 'retry-after': '1' });
      res.end();
      return true;
    };
    expect((await make().repo(loopRepo())).ok).toBe(true);
    hook = undefined;
  });

  it('refuses to follow a redirect to another host and keeps the credential at home', async () => {
    azure = new FakeAzure();
    let seenAuth: string | undefined;
    hook = (req, res) => {
      seenAuth = req.headers.authorization;
      res.writeHead(302, { location: 'http://evil.invalid/steal' });
      res.end();
      return true;
    };
    const r = await make().repo(loopRepo());
    expect(r.ok ? 'ok' : r.error.code).toBe('Io');
    expect(seenAuth).toBeDefined();
    hook = undefined;
  });

  it('follows a same-host redirect', async () => {
    azure = new FakeAzure();
    hook = (req, res) => {
      if (req.url?.startsWith('/redir') === true) {
        req.url = req.url.slice('/redir'.length);
        return false;
      }
      if (req.url?.startsWith('/acme/') === true) {
        res.writeHead(307, { location: `/redir${req.url}` });
        res.end();
        return true;
      }
      return false;
    };
    expect((await make().repo(loopRepo())).ok).toBe(true);
    hook = undefined;
  });

  it('fails with a retryable Io error when the server drops the connection', async () => {
    azure = new FakeAzure();
    hook = (req, res) => {
      req.socket.destroy();
      res.end();
      return true;
    };
    const r = await make().repo(loopRepo());
    expect(r.ok ? 'ok' : r.error.code).toBe('Io');
    expect(!r.ok && r.error.retryable).toBe(true);
    hook = undefined;
  });

  it('cancels an in-flight request whose response never arrives', async () => {
    azure = new FakeAzure();
    hook = () => true; // never answers
    const ac = new AbortController();
    const p = make().repo(loopRepo(), { signal: ac.signal });
    setTimeout(() => {
      ac.abort();
    }, 50);
    const r = await p;
    expect(r.ok ? 'ok' : r.error.code).toBe('Cancelled');
    hook = undefined;
  });

  it('rejects an oversized JSON response instead of buffering it', async () => {
    azure = new FakeAzure();
    hook = (_req, res) => {
      res.writeHead(200, { 'content-type': 'application/json' });
      res.write('{"value":[');
      const chunk = '1,'.repeat(1024 * 1024);
      for (let i = 0; i < 10; i++) res.write(chunk);
      res.end('2]}');
      return true;
    };
    const r = await make().pullRequests.list(loopRepo(), {});
    expect(r.ok ? 'ok' : r.error.code).toBe('Io');
    hook = undefined;
  });

  it('streams a large pull request diff from many files within limits', async () => {
    azure = new FakeAzure();
    azure.changes.length = 0;
    const big = Array.from({ length: 5000 }, (_, i) => `line ${i}\n`).join('');
    azure.files.set(`${'0'.repeat(39)}1:/big.txt`, big);
    azure.files.set(`${'0'.repeat(39)}2:/big.txt`, big.replace('line 2500\n', 'changed\n'));
    azure.changes.push({ path: '/big.txt', changeType: 'edit' });
    const r = await make().pullRequests.diff(loopRepo(), 7);
    expect(r.ok && r.value).toContain('-line 2500\n+changed\n');
  });

  it('never sends the token anywhere but the Authorization header', async () => {
    azure = new FakeAzure();
    await make().repo(loopRepo());
    const seen = JSON.stringify(
      azure.log.map((l) => ({ path: l.path, query: l.query.toString(), body: l.body })),
    );
    expect(seen).not.toContain(fakeToken);
  });
});

describe('MockAgent hygiene', () => {
  it('refuses real network access', async () => {
    const azure = new FakeAzure();
    const agent = mockAgent(azure);
    const http = undiciHttpClient(agent);
    const r = await http.request({ method: 'GET', url: 'https://example.com/' });
    expect(r.ok).toBe(false);
    await agent.close();
  });
});
