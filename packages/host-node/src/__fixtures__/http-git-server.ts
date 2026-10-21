/**
 * A local smart-HTTP git server for the credential-flow e2e tests (a copy of api-remote's test
 * fixture, which host-node cannot import): `git http-backend` (CGI) behind a Node HTTP server
 * on 127.0.0.1 (ephemeral port) that demands HTTP Basic authentication with one obviously fake
 * user/token pair. Nothing leaves loopback.
 */
import { spawn, type ChildProcess } from 'node:child_process';
import { createServer, type Server } from 'node:http';
import type { AddressInfo } from 'node:net';

/** A running server. */
export interface LocalHttpGitServer {
  /** Base URL; append `/<repo>.git`. */
  readonly url: string;
  /** Requests seen, with whether they were authenticated. */
  readonly requests: readonly { readonly path: string; readonly authenticated: boolean }[];
  close(): Promise<void>;
}

function headerEnd(buf: Buffer): { at: number; sep: number } | undefined {
  const crlf = buf.indexOf('\r\n\r\n');
  const lf = buf.indexOf('\n\n');
  if (crlf >= 0 && (lf < 0 || crlf < lf)) return { at: crlf, sep: 4 };
  if (lf >= 0) return { at: lf, sep: 2 };
  return undefined;
}

/** Serves the bare repositories under `root` over smart HTTP with Basic authentication. */
export async function startHttpGitServer(o: {
  readonly git: string;
  readonly root: string;
  readonly env: Readonly<Record<string, string>>;
  readonly user: string;
  readonly password: string;
}): Promise<LocalHttpGitServer> {
  const requests: { path: string; authenticated: boolean }[] = [];
  const expected = `Basic ${Buffer.from(`${o.user}:${o.password}`).toString('base64')}`;
  const children = new Set<ChildProcess>();
  const server: Server = createServer((req, res) => {
    const url = new URL(req.url ?? '/', 'http://127.0.0.1');
    const authenticated = req.headers.authorization === expected;
    requests.push({ path: url.pathname, authenticated });
    if (!authenticated) {
      res.writeHead(401, { 'WWW-Authenticate': 'Basic realm="git-averse-test"' });
      res.end('auth required\n');
      return;
    }
    const cgiEnv: Record<string, string> = {
      ...o.env,
      GIT_PROJECT_ROOT: o.root,
      GIT_HTTP_EXPORT_ALL: '1',
      GIT_HTTP_RECEIVE_PACK: 'true',
      REQUEST_METHOD: req.method ?? 'GET',
      PATH_INFO: decodeURIComponent(url.pathname),
      QUERY_STRING: url.search.replace(/^\?/, ''),
      CONTENT_TYPE: req.headers['content-type'] ?? '',
      REMOTE_USER: o.user,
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
      let status = 200;
      const headers: Record<string, string> = {};
      for (const line of head.subarray(0, end.at).toString('latin1').split(/\r?\n/)) {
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
  const { port } = server.address() as AddressInfo;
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
