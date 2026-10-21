import { createServer, type IncomingMessage, type Server, type ServerResponse } from 'node:http';
import { connect, type AddressInfo, type Socket } from 'node:net';
import { join } from 'node:path';

import { afterAll, beforeAll, describe, expect, it } from 'vitest';

import { secret } from '@git-averse/kernel';

import { makeTempDir, text } from '../__fixtures__/helpers.js';

import { NodeHttpClient } from './node-http-client.js';

interface Seen {
  readonly method: string;
  readonly url: string;
  readonly headers: IncomingMessage['headers'];
  readonly body: string;
}

let server: Server;
let base: string;
const seen: Seen[] = [];
const sockets = new Set<Socket>();

function route(req: IncomingMessage, res: ServerResponse, body: string): void {
  const url = new URL(req.url ?? '/', 'http://x');
  seen.push({
    method: req.method ?? '',
    url: url.pathname + url.search,
    headers: req.headers,
    body,
  });
  switch (url.pathname) {
    case '/hello':
      res.setHeader('X-Multi', ['a', 'b']);
      res.setHeader('Content-Type', 'text/plain; charset=utf-8');
      res.end('héllo');
      return;
    case '/echo':
      res.end(
        JSON.stringify({
          method: req.method,
          body,
          ua: req.headers['user-agent'],
          auth: req.headers.authorization ?? null,
        }),
      );
      return;
    case '/status':
      res.statusCode = Number(url.searchParams.get('code') ?? '500');
      res.end('status body');
      return;
    case '/redirect': {
      const to = url.searchParams.get('to') ?? '/hello';
      res.statusCode = Number(url.searchParams.get('code') ?? '302');
      res.setHeader('Location', to);
      res.end('moved');
      return;
    }
    case '/loop':
      res.statusCode = 302;
      res.setHeader('Location', '/loop');
      res.end();
      return;
    case '/big':
      res.end(Buffer.alloc(Number(url.searchParams.get('n') ?? '0'), 97));
      return;
    case '/slow':
      // Never answers; the client's deadline must fire.
      return;
    default:
      res.statusCode = 404;
      res.end();
  }
}

beforeAll(async () => {
  server = createServer((req, res) => {
    const chunks: Buffer[] = [];
    req.on('data', (c: Buffer) => chunks.push(c));
    req.on('end', () => {
      route(req, res, Buffer.concat(chunks).toString('utf8'));
    });
  });
  server.on('connection', (s) => {
    sockets.add(s);
    s.on('close', () => sockets.delete(s));
  });
  await new Promise<void>((r) => server.listen(0, '127.0.0.1', r));
  base = `http://127.0.0.1:${String((server.address() as AddressInfo).port)}`; // listening on TCP
});

afterAll(async () => {
  for (const s of sockets) s.destroy();
  await new Promise<void>((r) =>
    server.close(() => {
      r();
    }),
  );
});

const client = new NodeHttpClient({ userAgent: 'git-averse-test/1.0', timeoutMs: 5000 });

describe('NodeHttpClient against a local server', () => {
  it('GETs a body with lower-cased, joined headers and the user agent', async () => {
    const r = await client.request({ method: 'GET', url: `${base}/hello` });
    expect(r.ok).toBe(true);
    if (!r.ok) return;
    expect(r.value.status).toBe(200);
    expect(text(r.value.body)).toBe('héllo');
    expect(r.value.headers['x-multi']).toBe('a, b');
    expect(r.value.headers['content-type']).toBe('text/plain; charset=utf-8');
    expect(r.value.url).toBe(`${base}/hello`);
    expect(seen.at(-1)?.headers['user-agent']).toBe('git-averse-test/1.0');
  });

  it('POSTs string and byte bodies; caller headers (incl. Secret values and User-Agent) win', async () => {
    const r = await client.request({
      method: 'POST',
      url: `${base}/echo`,
      body: 'payload ü',
      headers: { 'User-Agent': 'custom', Authorization: secret('Bearer t0k3n') },
    });
    expect(r.ok && JSON.parse(text(r.value.body))).toEqual({
      method: 'POST',
      body: 'payload ü',
      ua: 'custom',
      auth: 'Bearer t0k3n',
    });
    const bytes = await client.request({
      method: 'PUT',
      url: `${base}/echo`,
      body: new TextEncoder().encode('raw'),
    });
    expect(bytes.ok && JSON.parse(text(bytes.value.body))).toMatchObject({
      method: 'PUT',
      body: 'raw',
    });
  });

  it('HEAD has an empty body; non-2xx statuses are Ok', async () => {
    const head = await client.request({ method: 'HEAD', url: `${base}/hello` });
    expect(head.ok && head.value.body.byteLength).toBe(0);
    for (const code of [404, 500, 503]) {
      const r = await client.request({ method: 'GET', url: `${base}/status?code=${String(code)}` });
      expect(r.ok && r.value.status).toBe(code);
    }
  });

  it('follows redirects and reports the final URL', async () => {
    const r = await client.request({ method: 'GET', url: `${base}/redirect?to=/hello` });
    expect(r.ok && r.value.status).toBe(200);
    expect(r.ok && r.value.url).toBe(`${base}/hello`);
    const chained = await client.request({
      method: 'GET',
      url: `${base}/redirect?code=301&to=${encodeURIComponent('/redirect?code=308&to=/hello')}`,
    });
    expect(chained.ok && text(chained.value.body)).toBe('héllo');
  });

  it('303 (and 302 for POST) switch to GET without a body; 307 keeps method and body', async () => {
    const r303 = await client.request({
      method: 'POST',
      url: `${base}/redirect?code=303&to=/echo`,
      body: 'x',
    });
    expect(r303.ok && JSON.parse(text(r303.value.body))).toMatchObject({ method: 'GET', body: '' });
    const r302 = await client.request({
      method: 'POST',
      url: `${base}/redirect?code=302&to=/echo`,
      body: 'x',
    });
    expect(r302.ok && JSON.parse(text(r302.value.body))).toMatchObject({ method: 'GET' });
    const r307 = await client.request({
      method: 'POST',
      url: `${base}/redirect?code=307&to=/echo`,
      body: 'kept',
    });
    expect(r307.ok && JSON.parse(text(r307.value.body))).toMatchObject({
      method: 'POST',
      body: 'kept',
    });
    const head = await client.request({
      method: 'HEAD',
      url: `${base}/redirect?code=303&to=/hello`,
    });
    expect(head.ok && head.value.status).toBe(200);
  });

  it('drops credentials on a cross-origin redirect but keeps them on the same origin', async () => {
    const other = base.replace('127.0.0.1', 'localhost');
    const cross = await client.request({
      method: 'GET',
      url: `${base}/redirect?to=${encodeURIComponent(`${other}/echo`)}`,
      headers: { authorization: secret('Bearer s3cr3t') },
    });
    expect(cross.ok && JSON.parse(text(cross.value.body))).toMatchObject({ auth: null });
    const same = await client.request({
      method: 'GET',
      url: `${base}/redirect?to=/echo`,
      headers: { authorization: secret('Bearer s3cr3t') },
    });
    expect(same.ok && JSON.parse(text(same.value.body))).toMatchObject({ auth: 'Bearer s3cr3t' });
  });

  it('can return the redirect itself', async () => {
    const r = await client.request({
      method: 'GET',
      url: `${base}/redirect?to=/hello`,
      followRedirects: false,
    });
    expect(r.ok && r.value.status).toBe(302);
    expect(r.ok && r.value.headers['location']).toBe('/hello');
  });

  it('fails with Io on redirect loops and non-HTTP redirect targets', async () => {
    const loop = await client.request({ method: 'GET', url: `${base}/loop` });
    expect(!loop.ok && loop.error.code).toBe('Io');
    expect(!loop.ok && loop.error.message.key).toBe('error.http.redirects');
    const ftp = await client.request({
      method: 'GET',
      url: `${base}/redirect?to=${encodeURIComponent('ftp://x/y')}`,
    });
    expect(!ftp.ok && ftp.error.code).toBe('InvalidArgument');
  });

  it('enforces maxResponseBytes', async () => {
    const ok = await client.request({
      method: 'GET',
      url: `${base}/big?n=1000`,
      maxResponseBytes: 1000,
    });
    expect(ok.ok && ok.value.body.byteLength).toBe(1000);
    const big = await client.request({
      method: 'GET',
      url: `${base}/big?n=5000000`,
      maxResponseBytes: 1000,
    });
    expect(!big.ok && big.error.code).toBe('Io');
    expect(!big.ok && big.error.message.key).toBe('error.http.tooLarge');
    const large = await client.request({ method: 'GET', url: `${base}/big?n=5000000` });
    expect(large.ok && large.value.body.byteLength).toBe(5_000_000);
  });

  it('times out with Timeout (call option and constructor default)', async () => {
    const r = await client.request({ method: 'GET', url: `${base}/slow` }, { timeoutMs: 100 });
    expect(!r.ok && r.error.code).toBe('Timeout');
    const short = new NodeHttpClient({ userAgent: 'x', timeoutMs: 100 });
    const d = await short.request({ method: 'GET', url: `${base}/slow` });
    expect(!d.ok && d.error.code).toBe('Timeout');
    await short.dispose();
  });

  it('cancels with Cancelled', async () => {
    const c = new AbortController();
    const pending = client.request({ method: 'GET', url: `${base}/slow` }, { signal: c.signal });
    setTimeout(() => {
      c.abort();
    }, 50);
    const r = await pending;
    expect(!r.ok && r.error.code).toBe('Cancelled');
    const pre = await client.request(
      { method: 'GET', url: `${base}/hello` },
      { signal: AbortSignal.abort() },
    );
    expect(!pre.ok && pre.error.code).toBe('Cancelled');
  });

  it('reports a refused connection as retryable Io', async () => {
    const closed = createServer();
    await new Promise<void>((r) => closed.listen(0, '127.0.0.1', r));
    const port = (closed.address() as AddressInfo).port; // listening on TCP
    await new Promise<void>((r) =>
      closed.close(() => {
        r();
      }),
    );
    const r = await client.request({ method: 'GET', url: `http://127.0.0.1:${String(port)}/` });
    expect(!r.ok && r.error.code).toBe('Io');
    expect(!r.ok && r.error.retryable).toBe(true);
  });

  it('rejects malformed and non-HTTP URLs with InvalidArgument', async () => {
    for (const url of ['not a url', 'ftp://example.com/x', 'file:///etc/passwd', '']) {
      const r = await client.request({ method: 'GET', url });
      expect(!r.ok && r.error.code).toBe('InvalidArgument');
    }
  });

  it('never leaks URL credentials into errors', async () => {
    const r = await client.request({ method: 'GET', url: 'http://user:hunter2@127.0.0.1:1/' });
    expect(r.ok).toBe(false);
    expect(JSON.stringify(r)).not.toContain('hunter2');
  });

  it('fails with Io when the CA file is missing, and after dispose', async () => {
    const tmp = await makeTempDir();
    try {
      const withCa = new NodeHttpClient({ userAgent: 'x', caFile: join(tmp.path, 'missing.pem') });
      const r = await withCa.request({ method: 'GET', url: `${base}/hello` });
      expect(!r.ok && r.error.code).toBe('Io');
      expect(!r.ok && r.error.message.key).toBe('error.http.caFile');
    } finally {
      await tmp.dispose();
    }
    const disposable = new NodeHttpClient({ userAgent: 'x' });
    expect((await disposable.request({ method: 'GET', url: `${base}/hello` })).ok).toBe(true);
    await disposable.dispose();
    await disposable.dispose();
    const after = await disposable.request({ method: 'GET', url: `${base}/hello` });
    expect(!after.ok && after.error.code).toBe('Io');
  });
});

describe('NodeHttpClient through a proxy', () => {
  let proxy: Server;
  let proxyUrl: string;
  const tunnels: { readonly target: string; readonly auth: string | undefined }[] = [];
  const proxySockets = new Set<Socket>();

  beforeAll(async () => {
    // A minimal CONNECT proxy, as corporate proxies and HTTPS_PROXY setups provide.
    proxy = createServer((_req, res) => {
      res.statusCode = 405;
      res.end();
    });
    proxy.on('connect', (req: IncomingMessage, clientSocket: Socket, head: Buffer) => {
      tunnels.push({ target: req.url ?? '', auth: req.headers['proxy-authorization'] });
      const [host, port] = (req.url ?? '').split(':');
      const upstream = connect(Number(port), host ?? '127.0.0.1', () => {
        clientSocket.write('HTTP/1.1 200 Connection Established\r\n\r\n');
        upstream.write(head);
        upstream.pipe(clientSocket);
        clientSocket.pipe(upstream);
      });
      for (const s of [upstream, clientSocket]) {
        proxySockets.add(s);
        s.on('error', () => s.destroy());
        s.on('close', () => proxySockets.delete(s));
      }
    });
    await new Promise<void>((r) => proxy.listen(0, '127.0.0.1', r));
    proxyUrl = `http://127.0.0.1:${String((proxy.address() as AddressInfo).port)}`; // listening on TCP
  });

  afterAll(async () => {
    for (const s of proxySockets) s.destroy();
    await new Promise<void>((r) =>
      proxy.close(() => {
        r();
      }),
    );
  });

  it('tunnels requests through the configured proxy (with proxy credentials)', async () => {
    const viaProxy = new NodeHttpClient({
      userAgent: 'x',
      proxy: proxyUrl.replace('http://', 'http://pu:pp@'),
    });
    const r = await viaProxy.request({ method: 'GET', url: `${base}/hello` });
    expect(r.ok && text(r.value.body)).toBe('héllo');
    const target = base.replace('http://', '');
    expect(tunnels.at(-1)?.target).toBe(target);
    expect(tunnels.at(-1)?.auth).toBe(`Basic ${Buffer.from('pu:pp').toString('base64')}`);
    await viaProxy.dispose();
  });

  it('honours the deadline through the proxy', async () => {
    const viaProxy = new NodeHttpClient({ userAgent: 'x', proxy: proxyUrl, timeoutMs: 150 });
    const r = await viaProxy.request({ method: 'GET', url: `${base}/slow` });
    expect(!r.ok && r.error.code).toBe('Timeout');
    await viaProxy.dispose();
  });

  it('rejects an invalid proxy URL with InvalidArgument', async () => {
    const bad = new NodeHttpClient({ userAgent: 'x', proxy: 'socks5://nope' });
    const r = await bad.request({ method: 'GET', url: `${base}/hello` });
    expect(!r.ok && r.error.code).toBe('InvalidArgument');
  });

  it('a dead proxy is a retryable Io error', async () => {
    const dead = new NodeHttpClient({
      userAgent: 'x',
      proxy: 'http://127.0.0.1:1',
      timeoutMs: 2000,
    });
    const r = await dead.request({ method: 'GET', url: `${base}/hello` });
    expect(!r.ok && r.error.code).toBe('Io');
    await dead.dispose();
  });
});
