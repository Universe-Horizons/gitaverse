/**
 * Integration over a real local HTTP server on 127.0.0.1 (ephemeral port) with a GHES-style
 * `http://` base URL: redirects of renamed repositories, refusal of cross-origin redirects (the
 * token must never reach the other server), transient failures with real backoff timers, request
 * body and header integrity, and the shared contract.
 */
import { createServer, type IncomingMessage, type Server, type ServerResponse } from 'node:http';
import type { AddressInfo } from 'node:net';

import { request } from 'undici';
import { afterEach, describe, expect, it } from 'vitest';

import {
  AppError,
  err,
  ok,
  secret,
  type AsyncResult,
  type CallOptions,
  type Release,
} from '@git-averse/kernel';
import type { ClockPort, HttpClientPort, HttpRequest, HttpResponse } from '@git-averse/ports';
import { RecordingLogger } from '@git-averse/testing';

import { GithubSimulator, TOKEN } from './__fixtures__/github-server.js';
import { githubSubject } from './__fixtures__/subject.js';
import { githubProvider } from './factory.js';
import type { HostedRepoId, HostingProviderPort } from './hosting-port.js';
import { hostingProviderContract } from './hosting-provider.contract.js';

/** Real network client for loopback servers only. */
class LoopbackHttp implements HttpClientPort {
  async request(req: HttpRequest, o?: CallOptions): AsyncResult<HttpResponse> {
    const url = new URL(req.url);
    if (url.hostname !== '127.0.0.1')
      throw new Error(`test client refuses non-loopback ${req.url}`);
    const headers: Record<string, string> = {};
    for (const [k, v] of Object.entries(req.headers ?? {})) headers[k] = String(v);
    try {
      const res = await request(req.url, {
        method: req.method,
        headers,
        ...(req.body === undefined ? {} : { body: req.body }),
        ...(o?.signal === undefined ? {} : { signal: o.signal }),
        maxRedirections: 0,
      });
      const out: Record<string, string> = {};
      for (const [k, v] of Object.entries(res.headers))
        out[k.toLowerCase()] = Array.isArray(v) ? v.join(', ') : (v ?? '');
      return ok({
        status: res.statusCode,
        headers: out,
        body: new Uint8Array(await res.body.arrayBuffer()),
        url: req.url,
      });
    } catch (e) {
      if (o?.signal?.aborted === true) return err(AppError.cancelled());
      return err(
        AppError.create({
          code: 'Io',
          message: { key: 'test.net', fallback: String(e) },
          retryable: true,
        }),
      );
    }
  }
}

const realClock: ClockPort = {
  now: () => Date.now(),
  monotonic: () => performance.now(),
  setTimeout(fn, ms): Release {
    const t = setTimeout(fn, ms);
    return {
      release: () => {
        clearTimeout(t);
      },
    };
  },
  setInterval(fn, ms): Release {
    const t = setInterval(fn, ms);
    return {
      release: () => {
        clearInterval(t);
      },
    };
  },
};

interface Served {
  readonly server: Server;
  readonly origin: string;
  readonly seen: {
    method: string;
    url: string;
    headers: IncomingMessage['headers'];
    body: string;
  }[];
}

const servers: Server[] = [];
afterEach(async () => {
  await Promise.all(
    servers.splice(0).map(
      (s) =>
        new Promise<void>((r) => {
          s.closeAllConnections();
          s.close(() => {
            r();
          });
        }),
    ),
  );
});

async function serve(
  handler: (req: IncomingMessage, res: ServerResponse, body: string, seen: Served['seen']) => void,
): Promise<Served> {
  const seen: Served['seen'] = [];
  const server = createServer((req, res) => {
    const chunks: Buffer[] = [];
    req.on('data', (c: Buffer) => chunks.push(c));
    req.on('end', () => {
      const body = Buffer.concat(chunks).toString('utf8');
      seen.push({ method: req.method ?? '', url: req.url ?? '', headers: req.headers, body });
      handler(req, res, body, seen);
    });
  });
  servers.push(server);
  await new Promise<void>((r) => server.listen(0, '127.0.0.1', r));
  return { server, origin: `http://127.0.0.1:${(server.address() as AddressInfo).port}`, seen };
}

const connect = (origin: string, token: string | null = TOKEN): HostingProviderPort =>
  githubProvider.create({
    http: new LoopbackHttp(),
    clock: realClock,
    logger: new RecordingLogger(),
    host: new URL(origin).host,
    baseUrl: origin,
    token: async () => ok(token === null ? null : secret(token)),
  });

const repo = (origin: string): HostedRepoId => ({
  host: new URL(origin).host,
  owner: 'acme',
  name: 'app',
});

describe('over a real local server (GHES-style http base URL)', () => {
  hostingProviderContract('loopback GHES', async () => {
    const sim = new GithubSimulator({
      apiPrefix: '/api/v3',
      graphqlPath: '/api/graphql',
      origin: 'http://placeholder',
      web: 'http://placeholder',
    });
    const s = await serve((req, res, body) => {
      const headers: Record<string, string> = {};
      for (const [k, v] of Object.entries(req.headers))
        headers[k] = Array.isArray(v) ? v.join(', ') : (v ?? '');
      const out = sim.handle({
        method: req.method ?? 'GET',
        url: new URL(req.url ?? '/', 'http://x'),
        headers,
        body: body === '' ? undefined : body,
      });
      res.writeHead(out.status, out.headers);
      res.end(out.body);
    });
    const host = new URL(s.origin).host;
    const subject = await githubSubject(sim, () => Promise.resolve({ http: new LoopbackHttp() }), {
      host,
      baseUrl: s.origin,
    });
    return {
      ...subject,
      repo: { ...subject.repo, host },
      missingRepo: { ...subject.missingRepo, host },
    };
  });

  it('follows a same-origin 301 (renamed repository) and keeps the token', async () => {
    const s = await serve((req, res) => {
      if (req.url === '/api/v3/repos/acme/app') {
        res.writeHead(301, { location: '/api/v3/repositories/42' });
        res.end();
      } else {
        res.writeHead(200, { 'content-type': 'application/json' });
        res.end(
          JSON.stringify({
            name: 'app-new',
            full_name: 'acme/app-new',
            owner: { login: 'acme' },
            html_url: `${s.origin}/acme/app-new`,
            clone_url: `${s.origin}/acme/app-new.git`,
          }),
        );
      }
    });
    const r = await connect(s.origin).repo(repo(s.origin));
    expect(r.ok && r.value.id.name).toBe('app-new');
    expect(s.seen.map((x) => x.url)).toEqual(['/api/v3/repos/acme/app', '/api/v3/repositories/42']);
    expect(s.seen[1]?.headers.authorization).toBe(`Bearer ${TOKEN}`);
  });

  it('never sends the token to another origin on a cross-origin redirect', async () => {
    const other = await serve((_req, res) => {
      res.writeHead(200);
      res.end('{}');
    });
    const s = await serve((_req, res) => {
      res.writeHead(302, { location: `${other.origin}/steal` });
      res.end();
    });
    const r = await connect(s.origin).currentUser();
    expect(r.ok).toBe(false);
    expect(other.seen).toHaveLength(0);
  });

  it('retries a transient 503 on a read with real backoff and then succeeds', async () => {
    let n = 0;
    const s = await serve((_req, res) => {
      if (n++ === 0) {
        res.writeHead(503);
        res.end('busy');
        return;
      }
      res.writeHead(200, { 'content-type': 'application/json' });
      res.end(JSON.stringify({ login: 'octocat' }));
    });
    const t0 = Date.now();
    const r = await connect(s.origin).currentUser();
    expect(r.ok && r.value.login).toBe('octocat');
    expect(Date.now() - t0).toBeGreaterThanOrEqual(240);
    expect(s.seen).toHaveLength(2);
  });

  it('sends exact JSON bodies (unicode, CRLF) and per-request headers', async () => {
    const s = await serve((_req, res) => {
      res.writeHead(201, { 'content-type': 'application/json' });
      res.end(
        JSON.stringify({
          number: 9,
          title: 'x',
          html_url: 'http://h/9',
          state: 'open',
          user: { login: 'octocat' },
          labels: [],
          assignees: [],
        }),
      );
    });
    const r = await connect(s.origin).issues.create(repo(s.origin), {
      title: 'Grüße \u{1F680}',
      body: 'a\r\nb',
      labels: [],
      assignees: [],
    });
    expect(r.ok).toBe(true);
    expect(JSON.parse(s.seen[0]?.body ?? '{}')).toEqual({
      title: 'Grüße \u{1F680}',
      body: 'a\r\nb',
      labels: [],
      assignees: [],
    });
    expect(s.seen[0]?.headers['content-type']).toMatch(/^application\/json/);
    expect(s.seen[0]?.headers['x-github-api-version']).toBe('2022-11-28');
    expect(s.seen[0]?.method).toBe('POST');
  });

  it('an aborted request is Cancelled and the connection is not left hanging', async () => {
    const s = await serve(() => {
      /* never answers */
    });
    const ac = new AbortController();
    const p = connect(s.origin).currentUser({ signal: ac.signal });
    setTimeout(() => {
      ac.abort();
    }, 50);
    const r = await p;
    expect(!r.ok && r.error.code).toBe('Cancelled');
  });

  it('a connection refused is a retryable Io error (after the bounded retries)', async () => {
    const s = await serve(() => {
      /* closed below */
    });
    const origin = s.origin;
    await new Promise<void>((r) =>
      s.server.close(() => {
        r();
      }),
    );
    const r = await connect(origin).currentUser();
    expect(!r.ok && r.error.code).toBe('Io');
    expect(!r.ok && r.error.retryable).toBe(true);
  }, 15_000);
});
