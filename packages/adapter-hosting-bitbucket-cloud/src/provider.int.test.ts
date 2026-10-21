/** The adapter over real HTTP: a local server speaking the imitation API on 127.0.0.1. */
import { createServer, type IncomingMessage, type Server, type ServerResponse } from 'node:http';
import type { AddressInfo } from 'node:net';

import { afterEach, describe, expect, it } from 'vitest';

import { ok, secret } from '@git-averse/kernel';
import { RecordingLogger } from '@git-averse/testing';

import { FakeBitbucket, InstantClock, ann, token } from './__fixtures__/fake-bitbucket.js';
import { bad, code, repo, val } from './__fixtures__/helpers.js';
import { UndiciHttpClient } from './__fixtures__/undici-http.js';
import { hostingProviderContract } from './hosting-provider.contract.js';
import type { HostingProviderPort } from './provider-types.js';

import { bitbucketCloudProvider } from './index.js';

interface Live {
  readonly server: Server;
  readonly base: string;
  readonly world: FakeBitbucket;
  readonly seen: IncomingMessage[];
  delayMs: number;
}

const open: Server[] = [];
afterEach(async () => {
  await Promise.all(
    open.splice(0).map(
      (s) =>
        new Promise((r) => {
          s.closeAllConnections();
          s.close(r);
        }),
    ),
  );
});

async function serve(
  world: FakeBitbucket,
  handler?: (req: IncomingMessage, res: ServerResponse) => boolean,
): Promise<Live> {
  const seen: IncomingMessage[] = [];
  const live: Live = { server: undefined as never, base: '', world, seen, delayMs: 0 };
  const server = createServer((req, res) => {
    seen.push(req);
    if (handler?.(req, res) === true) return;
    const chunks: Buffer[] = [];
    req.on('data', (c: Buffer) => chunks.push(c));
    req.on('end', () => {
      const headers: Record<string, string> = {};
      for (const [k, v] of Object.entries(req.headers)) if (typeof v === 'string') headers[k] = v;
      const body = Buffer.concat(chunks).toString('utf8');
      const r = world.respond({
        method: req.method as 'GET',
        url: `http://127.0.0.1:${(server.address() as AddressInfo).port}${req.url ?? ''}`,
        headers,
        ...(body === '' ? {} : { body }),
      });
      const send = (): void => {
        res.writeHead(r.status, r.headers ?? {});
        res.end(
          typeof r.body === 'string'
            ? r.body
            : r.body === undefined
              ? undefined
              : Buffer.from(r.body),
        );
      };
      if (live.delayMs > 0) setTimeout(send, live.delayMs);
      else send();
    });
  });
  await new Promise<void>((r) => server.listen(0, '127.0.0.1', r));
  open.push(server);
  const port = (server.address() as AddressInfo).port;
  const base = `http://127.0.0.1:${port}/2.0`;
  world.apiBase = base;
  return Object.assign(live, { server, base });
}

function client(
  base: string,
  tok = token(ann, 'app'),
  clock = new InstantClock(),
): HostingProviderPort {
  return bitbucketCloudProvider.create({
    http: new UndiciHttpClient(),
    clock,
    logger: new RecordingLogger(),
    host: 'bitbucket.org',
    baseUrl: base,
    token: () => Promise.resolve(ok(tok)),
  });
}

function seeded(): FakeBitbucket {
  const w = new FakeBitbucket();
  w.addRepo('acme', 'app');
  w.addPull('acme/app');
  w.addPull('acme/app', { state: 'DECLINED' });
  w.addIssue('acme/app');
  return w;
}

// The shared contract over real sockets (each subject gets its own server).
hostingProviderContract('bitbucket cloud over HTTP', async () => {
  const w = seeded();
  const live = await serve(w);
  const limitedWorld = new FakeBitbucket();
  limitedWorld.rateLimit = 1000;
  const limited = await serve(limitedWorld);
  return {
    provider: client(live.base),
    anonymous: client(live.base, null as never),
    badToken: client(live.base, secret('ann:wrong')),
    rateLimited: client(limited.base),
    host: 'bitbucket.org',
    login: 'ann',
    repo: { host: 'bitbucket.org', owner: 'acme', name: 'app' },
    missingRepo: { host: 'bitbucket.org', owner: 'acme', name: 'missing' },
    openPr: 1,
    openIssue: 1,
    mutable: true,
  };
});

describe('over a real socket', () => {
  it('sends the expected credentials and headers', async () => {
    const live = await serve(seeded());
    val(await client(live.base).currentUser());
    const req = live.seen[0]!;
    expect(req.headers.authorization).toBe(
      `Basic ${Buffer.from('ann:fake-app-password').toString('base64')}`,
    );
    expect(req.headers.accept).toBe('application/json');
    expect(req.headers['user-agent']).toBe('git-averse');
  });

  it('transfers a multi-megabyte unicode diff intact', async () => {
    const w = seeded();
    w.diffText = `diff --git a/ü b/ü\r\n${'+ünïcödé \u{1F600}\r\n'.repeat(300_000)}`;
    const live = await serve(w);
    const diff = val(await client(live.base).pullRequests.diff(repo, 1));
    expect(diff).toBe(w.diffText);
    expect(diff.length).toBeGreaterThan(3_000_000);
  });

  it('a rate limit travels as Retry-After over the wire', async () => {
    const w = seeded();
    w.rateLimit = 5;
    w.retryAfter = '90';
    const live = await serve(w);
    const e = bad(await client(live.base).pullRequests.list(repo, {}));
    expect(e.details).toMatchObject({ reason: 'rateLimited', retryAfterMs: 90_000 });
    expect(live.seen).toHaveLength(1);
  });

  it('retries 503 over the wire and then succeeds', async () => {
    const w = seeded();
    w.failures.push({ status: 503 }, { status: 502 });
    const clock = new InstantClock();
    const live = await serve(w);
    expect(val(await client(live.base, token(ann, 'app'), clock).currentUser()).login).toBe('ann');
    expect(clock.waits).toEqual([200, 800]);
    expect(live.seen).toHaveLength(3);
  });

  it('connection refused is a retryable Io error, retried for reads', async () => {
    const live = await serve(seeded());
    const base = live.base;
    await new Promise((r) => {
      live.server.closeAllConnections();
      live.server.close(r);
    });
    const clock = new InstantClock();
    const e = bad(await client(base, token(ann, 'app'), clock).repo(repo));
    expect(e.code).toBe('Io');
    expect(e.retryable).toBe(true);
    expect(clock.waits).toEqual([200, 800]);
  });

  it('a request that is cancelled in flight returns Cancelled promptly', async () => {
    const live = await serve(seeded());
    live.delayMs = 2000;
    const ac = new AbortController();
    const started = Date.now();
    const p = client(live.base).repo(repo, { signal: ac.signal });
    setTimeout(() => {
      ac.abort();
    }, 50);
    expect(code(await p)).toBe('Cancelled');
    expect(Date.now() - started).toBeLessThan(1500);
  });

  it('a timeout surfaces as Timeout', async () => {
    const live = await serve(seeded());
    live.delayMs = 1000;
    expect(code(await client(live.base).currentUser({ timeoutMs: 50 }))).toBe('Timeout');
  });

  it('timeoutMs is one deadline across retries on a real clock', async () => {
    const w = seeded();
    w.failures.push({ status: 503 }, { status: 503 });
    const live = await serve(w);
    live.delayMs = 150;
    const realClock = {
      now: () => Date.now(),
      monotonic: () => performance.now(),
      setTimeout: (fn: () => void, ms: number) => {
        const t = setTimeout(fn, ms);
        return {
          release: () => {
            clearTimeout(t);
          },
        };
      },
      setInterval: () => ({ release: () => undefined }),
    };
    const started = Date.now();
    const p = client(live.base, token(ann, 'app'), realClock as unknown as InstantClock);
    // Each request alone fits in 400 ms; the three attempts plus backoff (>= 1.4 s) do not.
    expect(code(await p.repo(repo, { timeoutMs: 400 }))).toBe('Timeout');
    expect(Date.now() - started).toBeLessThan(1000);
  });

  it('follows a same-origin redirect and never sends credentials to another origin', async () => {
    const evilSeen: IncomingMessage[] = [];
    const evil = await serve(new FakeBitbucket(), (req, res) => {
      evilSeen.push(req);
      res.writeHead(200).end('{}');
      return true;
    });
    const w = seeded();
    const live = await serve(w, (req, res) => {
      if (req.url?.endsWith('/repositories/acme/app/pullrequests/1/diff')) {
        res.writeHead(302, { location: `${evil.base}/steal` }).end();
        return true;
      }
      return false;
    });
    const e = bad(await client(live.base).pullRequests.diff(repo, 1));
    expect(e.code).toBe('Io');
    expect(e.retryable).toBe(false);
    expect(evilSeen).toHaveLength(0);
    // ... while the legitimate same-origin redirect of the imitation works.
    const live2 = await serve(w);
    expect(val(await client(live2.base).pullRequests.diff(repo, 1))).toContain('diff --git');
  });

  it('a failed write is not repeated', async () => {
    const w = seeded();
    w.failures.push({ status: 503 });
    const live = await serve(w);
    const r = await client(live.base).pullRequests.create(repo, {
      title: 'T',
      body: '',
      head: { branch: 'x' },
      base: 'main',
      draft: false,
      reviewers: [],
      assignees: [],
      labels: [],
    });
    expect(code(r)).toBe('Io');
    expect(live.seen).toHaveLength(1);
  });

  it('a full review flow (comment, approve) works end to end', async () => {
    const w = seeded();
    const live = await serve(w);
    const p = client(live.base, token({ ...ann }, 'oauth'));
    const review = val(
      await p.pullRequests.review(repo, 1, {
        event: 'approve',
        body: 'ship it',
        comments: [{ path: 'a.ts', line: 2, side: 'right', body: 'nit', suggestion: 'x' }],
      }),
    );
    expect(review.state).toBe('approve');
    expect(w.comments.get('acme/app#1')).toHaveLength(2);
  });
});
