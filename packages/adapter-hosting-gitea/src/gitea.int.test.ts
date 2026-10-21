/**
 * Integration: the adapter over a real HTTP stack. Recorded-HTTP half: undici `MockAgent`
 * intercepts every request and answers from the in-memory Gitea. Local half: the same server
 * behind `node:http` on 127.0.0.1 (ephemeral port). No external network is ever touched.
 */
import { createServer, type IncomingMessage, type Server, type ServerResponse } from 'node:http';
import type { AddressInfo } from 'node:net';

import { MockAgent } from 'undici';
import { afterEach, describe, expect, it } from 'vitest';

import { ok, secret } from '@git-averse/kernel';
import { FakeClock, RecordingLogger } from '@git-averse/testing';

import { contractWorld } from './__fixtures__/contract-world.js';
import { FakeGitea } from './__fixtures__/fake-gitea.js';
import { goodToken, host } from './__fixtures__/harness.js';
import { code, fail, reason, val } from './__fixtures__/helpers.js';
import { UndiciHttpClient } from './__fixtures__/undici-http-client.js';
import type { HostedRepoId, HostingProviderPort } from './hosting-port.js';
import { hostingProviderContract } from './hosting-provider.contract.js';

import { giteaProvider } from './index.js';

/** Awaits `promise` while advancing the fake clock, so retry back-offs elapse. */
async function settle<T>(promise: Promise<T>, clock: FakeClock): Promise<T> {
  const state = { done: false };
  const finish = (): void => {
    state.done = true;
  };
  void promise.then(finish, finish);
  while (!state.done) {
    await new Promise((r) => setTimeout(r, 10));
    await clock.advance(5000);
  }
  return promise;
}

// ---------------------------------------------------------------------------------------------
// Recorded HTTP (MockAgent)
// ---------------------------------------------------------------------------------------------

function mockedHttp(world: FakeGitea): UndiciHttpClient {
  const agent = new MockAgent();
  agent.disableNetConnect();
  const pool = agent.get(world.origin);
  pool
    .intercept({ path: /.*/, method: /.*/ })
    .reply((opts) => {
      const body = typeof opts.body === 'string' ? opts.body : undefined;
      const headers: Record<string, string> = {};
      // MockAgent hands over the request header object with string values.
      const incoming = (opts.headers ?? {}) as Record<string, string>;
      for (const [k, v] of Object.entries(incoming)) headers[k.toLowerCase()] = v;
      const r = world.handle({
        method: opts.method as 'GET',
        url: `${world.origin}${opts.path}`,
        headers,
        ...(body === undefined ? {} : { body }),
      });
      return {
        statusCode: r.status,
        data: r.body ?? '',
        responseOptions: { headers: r.headers ?? {} },
      };
    })
    .persist();
  return new UndiciHttpClient(agent);
}

function connect(
  client: UndiciHttpClient,
  hostName: string,
  token: string | null,
  baseUrl?: string,
  clock: FakeClock = new FakeClock(),
): HostingProviderPort {
  return giteaProvider.create({
    http: client,
    clock,
    logger: new RecordingLogger(),
    host: hostName,
    ...(baseUrl === undefined ? {} : { baseUrl }),
    token: () => Promise.resolve(ok(token === null ? null : secret(token))),
  });
}

hostingProviderContract('gitea (undici MockAgent recorded HTTP)', () => {
  const w = contractWorld();
  const client = mockedHttp(w.world);
  const limitedClient = mockedHttp(w.limited);
  return Promise.resolve({
    provider: connect(client, host, goodToken),
    anonymous: connect(client, host, null),
    badToken: connect(client, host, 'fake-wrong-token'),
    rateLimited: connect(limitedClient, host, goodToken),
    host,
    login: 'ann',
    repo: w.repo,
    missingRepo: w.missingRepo,
    openPr: w.openPr,
    openIssue: w.openIssue,
    mutable: true,
  });
});

describe('through undici (MockAgent)', () => {
  const repo: HostedRepoId = { host, owner: 'acme', name: 'app' };

  it('sends the token header, the JSON body and the query string on the wire', async () => {
    const w = contractWorld();
    const client = mockedHttp(w.world);
    const p = connect(client, host, goodToken);
    val(await p.issues.list(repo, { state: 'all', search: 'a&b é', perPage: 5 }));
    const req = w.world.requests.at(-1);
    expect(req?.headers?.['authorization']).toBe(`token ${goodToken}`);
    const u = new URL(req?.url ?? '');
    expect(u.searchParams.get('q')).toBe('a&b é');
    expect(u.searchParams.get('limit')).toBe('5');
    expect(u.searchParams.get('type')).toBe('issues');
  });

  it('paginates with real Link headers across several pages', async () => {
    const w = contractWorld();
    const r = w.world.repos.get('acme/app');
    for (let i = 10; i < 30; i++) w.world.addIssue(r!, { number: i });
    const p = connect(mockedHttp(w.world), host, goodToken);
    const seen: number[] = [];
    let cursor: string | undefined;
    for (let pages = 0; pages < 10; pages++) {
      const page = val(
        await p.issues.list(repo, {
          state: 'all',
          perPage: 7,
          ...(cursor === undefined ? {} : { cursor }),
        }),
      );
      seen.push(...page.items.map((i) => i.number));
      if (page.nextCursor === null) break;
      cursor = page.nextCursor;
    }
    expect(new Set(seen).size).toBe(seen.length);
    expect(seen.length).toBe(21);
  });

  it('transports unicode, CRLF and a multi-megabyte diff byte-exactly', async () => {
    const w = contractWorld();
    const r = w.world.repos.get('acme/app');
    const diff = `diff --git a/日本.txt b/日本.txt\r\n${'+Zeile ü\r\n'.repeat(400_000)}`;
    w.world.addPull(r!, { number: 9, diff });
    const p = connect(mockedHttp(w.world), host, goodToken);
    expect(val(await p.pullRequests.diff(repo, 9))).toBe(diff);
  });

  it('a rate limit travels as a retryable Io with the Retry-After value', async () => {
    const w = contractWorld();
    w.world.rateLimitNext = 3600;
    const p = connect(mockedHttp(w.world), host, goodToken);
    const r = await p.repo(repo);
    expect(reason(r)).toBe('rateLimited');
    expect(fail(r).details['retryAfterMs']).toBe(3_600_000);
  });

  it('a full review flow: create PR, request review, approve as the reviewer, merge', async () => {
    const w = contractWorld();
    const r = w.world.repos.get('acme/app');
    w.world.addBranch(r!, 'topic');
    const client = mockedHttp(w.world);
    const ann = connect(client, host, goodToken);
    const bob = connect(client, host, 'fake-gitea-token-0002');
    const pr = val(
      await ann.pullRequests.create(repo, {
        title: 'Flow',
        body: '',
        head: { branch: 'topic' },
        base: 'main',
        draft: false,
        reviewers: ['bob'],
        assignees: [],
        labels: [],
      }),
    );
    expect(pr.reviewState).toBe('reviewRequired');
    val(
      await bob.pullRequests.review(repo, pr.number, {
        event: 'approve',
        body: 'LGTM',
        comments: [],
      }),
    );
    const after = val(await ann.pullRequests.get(repo, pr.number));
    expect(after.reviewState).toBe('approved');
    const merged = val(
      await ann.pullRequests.merge(repo, pr.number, {
        method: 'squash',
        expectedHeadSha: after.head.sha,
      }),
    );
    expect(merged.merged).toBe(true);
    expect(val(await ann.pullRequests.get(repo, pr.number)).state).toBe('merged');
  });

  it('a blocked network (no interceptor for the origin) is a retryable Io, not an exception', async () => {
    const w = contractWorld();
    const client = mockedHttp(w.world);
    const clock = new FakeClock();
    const p = connect(client, 'other.example.test', goodToken, undefined, clock);
    const r = await settle(p.repo({ host: 'other.example.test', owner: 'a', name: 'b' }), clock);
    expect(code(r)).toBe('Io');
    expect(fail(r).retryable).toBe(true);
  });
});

// ---------------------------------------------------------------------------------------------
// Local server on 127.0.0.1
// ---------------------------------------------------------------------------------------------

const servers: Server[] = [];

async function serve(
  handler: (req: IncomingMessage, res: ServerResponse, body: string) => void,
): Promise<string> {
  const server = createServer((req, res) => {
    const chunks: Buffer[] = [];
    req.on('data', (c: Buffer) => chunks.push(c));
    req.on('end', () => {
      handler(req, res, Buffer.concat(chunks).toString('utf8'));
    });
  });
  servers.push(server);
  await new Promise<void>((resolve) => server.listen(0, '127.0.0.1', resolve));
  return `http://127.0.0.1:${(server.address() as AddressInfo).port}`;
}

afterEach(async () => {
  await Promise.all(
    servers.splice(0).map(
      (s) =>
        new Promise<void>((resolve) => {
          s.closeAllConnections();
          s.close(() => {
            resolve();
          });
        }),
    ),
  );
});

async function localWorld(): Promise<{ world: FakeGitea; origin: string; hostName: string }> {
  const holder: { world?: FakeGitea } = {};
  const origin = await serve((req, res, body) => {
    if (holder.world === undefined) throw new Error('server used before setup');
    const r = holder.world.handle({
      method: req.method as 'GET',
      url: `${origin}${req.url ?? ''}`,
      headers: Object.fromEntries(Object.entries(req.headers).map(([k, v]) => [k, String(v)])),
      ...(body === '' ? {} : { body }),
    });
    res.writeHead(r.status, r.headers);
    res.end(r.body);
  });
  const world = new FakeGitea(new URL(origin).host, origin);
  holder.world = world;
  world.addUser('ann', goodToken);
  world.addUser('bob', 'fake-gitea-token-0002');
  return { world, origin, hostName: new URL(origin).host };
}

describe('against a local HTTP server on 127.0.0.1', () => {
  it('lists, creates and merges over real sockets', async () => {
    const { world, origin, hostName } = await localWorld();
    const r = world.addRepo('acme', 'app');
    world.addBranch(r, 'topic');
    const p = connect(new UndiciHttpClient(), hostName, goodToken, origin);
    const id: HostedRepoId = { host: hostName, owner: 'acme', name: 'app' };
    expect(val(await p.currentUser()).login).toBe('ann');
    expect(val(await p.repo(id)).httpsCloneUrl).toBe(`${origin}/acme/app.git`);
    const pr = val(
      await p.pullRequests.create(id, {
        title: 'Real socket 🚀',
        body: 'a\r\nb',
        head: { branch: 'topic' },
        base: 'main',
        draft: false,
        reviewers: [],
        assignees: [],
        labels: [],
      }),
    );
    expect(pr.title).toBe('Real socket 🚀');
    expect(val(await p.pullRequests.list(id, {})).items).toHaveLength(1);
    expect(val(await p.pullRequests.merge(id, pr.number, { method: 'merge' })).merged).toBe(true);
    expect(code(await p.pullRequests.get(id, 4242))).toBe('NotFound');
  });

  it('a refused connection (nothing listening) is a retryable Io', async () => {
    const dead = await serve(() => undefined);
    const deadHost = new URL(dead).host;
    for (const server of servers.splice(0)) {
      server.closeAllConnections();
      server.close();
    }
    const clock = new FakeClock();
    const p = connect(new UndiciHttpClient(), deadHost, goodToken, dead, clock);
    const r = await settle(p.repo({ host: deadHost, owner: 'a', name: 'b' }), clock);
    expect(code(r)).toBe('Io');
    expect(fail(r).retryable).toBe(true);
  });

  it('aborting while the server is slow returns Cancelled promptly', async () => {
    const origin = await serve(() => {
      // never answers
    });
    const hostName = new URL(origin).host;
    const p = connect(new UndiciHttpClient(), hostName, goodToken, origin);
    const ac = new AbortController();
    const pending = p.repo({ host: hostName, owner: 'a', name: 'b' }, { signal: ac.signal });
    setTimeout(() => {
      ac.abort();
    }, 50);
    expect(code(await pending)).toBe('Cancelled');
  });

  it('a deadline while the server is slow returns Timeout', async () => {
    const origin = await serve(() => undefined);
    const hostName = new URL(origin).host;
    const p = connect(new UndiciHttpClient(), hostName, goodToken, origin);
    const r = await p.repo({ host: hostName, owner: 'a', name: 'b' }, { timeoutMs: 100 });
    expect(code(r)).toBe('Timeout');
  });

  it('a redirect to another origin is refused and the other server never sees the token', async () => {
    const stolen: string[] = [];
    const evil = await serve((req, res) => {
      stolen.push(req.headers.authorization ?? '');
      res.writeHead(200);
      res.end('{}');
    });
    const origin = await serve((_req, res) => {
      res.writeHead(302, { location: `${evil}/steal` });
      res.end();
    });
    const hostName = new URL(origin).host;
    const p = connect(new UndiciHttpClient(), hostName, goodToken, origin);
    const r = await p.repo({ host: hostName, owner: 'a', name: 'b' });
    expect(code(r)).toBe('Io');
    expect(stolen).toEqual([]);
  });

  it('a server that answers garbage (HTML login page) gives ParseError', async () => {
    const origin = await serve((_req, res) => {
      res.writeHead(200, { 'content-type': 'text/html' });
      res.end('<html>Sign in</html>');
    });
    const hostName = new URL(origin).host;
    const p = connect(new UndiciHttpClient(), hostName, goodToken, origin);
    expect(code(await p.repo({ host: hostName, owner: 'a', name: 'b' }))).toBe('ParseError');
  });

  it('a transient 502 is retried over the wire (real clock-free path: FakeClock advances)', async () => {
    let hits = 0;
    const origin = await serve((_req, res) => {
      hits++;
      if (hits === 1) {
        res.writeHead(502);
        res.end();
      } else {
        res.writeHead(200, { 'content-type': 'application/json' });
        res.end(
          JSON.stringify({
            name: 'b',
            owner: { login: 'a' },
            full_name: 'a/b',
            default_branch: 'main',
          }),
        );
      }
    });
    const hostName = new URL(origin).host;
    const clock = new FakeClock();
    const p = giteaProvider.create({
      http: new UndiciHttpClient(),
      clock,
      logger: new RecordingLogger(),
      host: hostName,
      baseUrl: origin,
      token: () => Promise.resolve(ok(secret(goodToken))),
    });
    const pending = p.repo({ host: hostName, owner: 'a', name: 'b' });
    // The first request needs real I/O before the retry timer exists.
    for (let i = 0; i < 200 && clock.pendingTimers === 0; i++)
      await new Promise((r) => setTimeout(r, 5));
    await clock.advance(250);
    expect(val(await pending).id.name).toBe('b');
    expect(hits).toBe(2);
  });
});
