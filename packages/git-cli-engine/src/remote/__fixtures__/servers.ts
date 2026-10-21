/**
 * Local git servers for integration tests, bound to 127.0.0.1 on ephemeral ports and serving
 * bare repositories from a fixture directory. Nothing here touches the network beyond loopback.
 *
 * - {@link startHttpGitServer}: `git http-backend` (CGI) behind a Node HTTP server that demands
 *   HTTP Basic authentication with one fake user/token pair.
 * - {@link startGitDaemon}: `git daemon --export-all` (the `git://` protocol).
 */
import { spawn, type ChildProcess } from 'node:child_process';
import { createServer as createHttpServer, type Server } from 'node:http';
import { createConnection, createServer, type AddressInfo } from 'node:net';

/** A running local server. */
export interface LocalGitServer {
  /** Base URL; append `/<repo>.git`. */
  readonly url: string;
  /** Requests seen (method and path), for assertions. */
  readonly requests: readonly {
    readonly method: string;
    readonly path: string;
    readonly user: string | null;
  }[];
  close(): Promise<void>;
}

/** Credentials the HTTP server accepts (obviously fake). */
export interface BasicCredentials {
  readonly user: string;
  readonly password: string;
}

function headerEnd(buf: Buffer): { at: number; sep: number } | undefined {
  const crlf = buf.indexOf('\r\n\r\n');
  const lf = buf.indexOf('\n\n');
  if (crlf >= 0 && (lf < 0 || crlf < lf)) return { at: crlf, sep: 4 };
  if (lf >= 0) return { at: lf, sep: 2 };
  return undefined;
}

/** Starts an HTTP smart-protocol server with Basic auth over `git http-backend`. */
export async function startHttpGitServer(o: {
  readonly git: string;
  readonly root: string;
  readonly env: Readonly<Record<string, string>>;
  readonly credentials: BasicCredentials;
}): Promise<LocalGitServer> {
  const requests: { method: string; path: string; user: string | null }[] = [];
  const expected = `Basic ${Buffer.from(`${o.credentials.user}:${o.credentials.password}`).toString('base64')}`;
  const children = new Set<ChildProcess>();
  const server: Server = createHttpServer((req, res) => {
    const url = new URL(req.url ?? '/', 'http://127.0.0.1');
    const auth = req.headers.authorization ?? null;
    const user = auth === expected ? o.credentials.user : null;
    requests.push({ method: req.method ?? '', path: url.pathname, user });
    if (user === null) {
      res.writeHead(401, { 'WWW-Authenticate': 'Basic realm="git-averse-test"' });
      res.end('auth required\n');
      return;
    }
    const cgiEnv: Record<string, string> = {
      ...o.env,
      GIT_PROJECT_ROOT: o.root,
      GIT_HTTP_EXPORT_ALL: '1',
      REQUEST_METHOD: req.method ?? 'GET',
      PATH_INFO: decodeURIComponent(url.pathname),
      QUERY_STRING: url.search.replace(/^\?/, ''),
      CONTENT_TYPE: req.headers['content-type'] ?? '',
      REMOTE_USER: user,
      REMOTE_ADDR: '127.0.0.1',
    };
    const encoding = req.headers['content-encoding'];
    if (typeof encoding === 'string') cgiEnv['HTTP_CONTENT_ENCODING'] = encoding;
    const protocol = req.headers['git-protocol'];
    if (typeof protocol === 'string') cgiEnv['HTTP_GIT_PROTOCOL'] = protocol;
    const length = req.headers['content-length'];
    if (typeof length === 'string') cgiEnv['CONTENT_LENGTH'] = length;
    const child = spawn(o.git, ['http-backend'], { env: cgiEnv, stdio: ['pipe', 'pipe', 'pipe'] });
    children.add(child);
    child.on('exit', () => children.delete(child));
    req.pipe(child.stdin);
    let head = Buffer.alloc(0);
    let headersSent = false;
    child.stdout.on('data', (chunk: Buffer) => {
      if (headersSent) {
        res.write(chunk);
        return;
      }
      head = Buffer.concat([head, chunk]);
      const end = headerEnd(head);
      if (end === undefined) return;
      const lines = head.subarray(0, end.at).toString('latin1').split(/\r?\n/);
      let status = 200;
      const headers: Record<string, string> = {};
      for (const line of lines) {
        const colon = line.indexOf(':');
        if (colon < 0) continue;
        const name = line.slice(0, colon).trim();
        const value = line.slice(colon + 1).trim();
        if (name.toLowerCase() === 'status') status = Number.parseInt(value, 10);
        else headers[name] = value;
      }
      res.writeHead(status, headers);
      headersSent = true;
      const rest = head.subarray(end.at + end.sep);
      if (rest.length > 0) res.write(rest);
    });
    child.stdout.on('end', () => {
      if (!headersSent) res.writeHead(500);
      res.end();
    });
    child.stderr.resume();
  });
  await new Promise<void>((resolve) => server.listen(0, '127.0.0.1', resolve));
  const port = (server.address() as AddressInfo).port;
  return {
    url: `http://127.0.0.1:${String(port)}`,
    requests,
    close: () =>
      new Promise<void>((resolve) => {
        for (const c of children) c.kill('SIGKILL');
        server.closeAllConnections();
        server.close(() => {
          resolve();
        });
      }),
  };
}

async function freePort(): Promise<number> {
  const s = createServer();
  await new Promise<void>((resolve) => s.listen(0, '127.0.0.1', resolve));
  const port = (s.address() as AddressInfo).port;
  await new Promise<void>((resolve) =>
    s.close(() => {
      resolve();
    }),
  );
  return port;
}

function canConnect(port: number): Promise<boolean> {
  return new Promise((resolve) => {
    const c = createConnection(port, '127.0.0.1');
    c.once('connect', () => {
      c.destroy();
      resolve(true);
    });
    c.once('error', () => {
      resolve(false);
    });
  });
}

/** Starts `git daemon` serving `root` on 127.0.0.1. */
export async function startGitDaemon(o: {
  readonly git: string;
  readonly root: string;
  readonly env: Readonly<Record<string, string>>;
}): Promise<LocalGitServer> {
  for (let attempt = 0; attempt < 5; attempt++) {
    const port = await freePort();
    const child = spawn(
      o.git,
      [
        'daemon',
        '--reuseaddr',
        '--listen=127.0.0.1',
        `--port=${String(port)}`,
        '--export-all',
        '--informative-errors',
        `--base-path=${o.root}`,
        o.root,
      ],
      { env: { ...o.env }, stdio: 'ignore' },
    );
    const state = { exited: false };
    child.once('exit', () => {
      state.exited = true;
    });
    for (let i = 0; i < 100 && !state.exited; i++) {
      if (await canConnect(port)) {
        return {
          url: `git://127.0.0.1:${String(port)}`,
          requests: [],
          close: () =>
            new Promise<void>((resolve) => {
              if (state.exited) {
                resolve();
                return;
              }
              child.once('exit', () => {
                resolve();
              });
              child.kill('SIGKILL');
            }),
        };
      }
      await new Promise((r) => setTimeout(r, 50));
    }
    child.kill('SIGKILL');
  }
  throw new Error('git daemon did not start');
}
