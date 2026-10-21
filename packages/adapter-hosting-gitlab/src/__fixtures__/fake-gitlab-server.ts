/**
 * A small stateful GitLab API on 127.0.0.1 (ephemeral port), for integration tests that need
 * real HTTP: mutations, delays, redirects, huge bodies. It implements just what the tests use.
 */
import { createServer, type IncomingMessage, type Server, type ServerResponse } from 'node:http';
import type { AddressInfo } from 'node:net';

import { obj, payload } from './load.js';

export const serverToken = 'glpat-FAKE-local-server';

interface Mr {
  [k: string]: unknown;
  iid: number;
  state: string;
  sha: string;
  title: string;
}

export interface ServerRequestLog {
  readonly method: string;
  readonly url: string;
  readonly authorization: string | undefined;
  readonly body: string;
}

export class FakeGitlabServer {
  readonly requests: ServerRequestLog[] = [];
  readonly mrs = new Map<number, Mr>();
  readonly issues = new Map<number, Record<string, unknown>>();
  /** Delay every answer by this many ms (cancellation tests). */
  delayMs = 0;
  /** Extra behaviours keyed by path suffix. */
  readonly overrides = new Map<string, (res: ServerResponse) => unknown>();
  readonly #server: Server;
  #origin = '';

  private constructor() {
    this.#server = createServer((req, res) => {
      void this.#handle(req, res);
    });
  }

  static async start(): Promise<FakeGitlabServer> {
    const s = new FakeGitlabServer();
    await new Promise<void>((resolve) => s.#server.listen(0, '127.0.0.1', resolve));
    s.#origin = `http://127.0.0.1:${String((s.#server.address() as AddressInfo).port)}`; // TCP listener
    const mr = obj('mr-open') as Mr;
    s.mrs.set(7, mr);
    s.issues.set(3, obj('issue'));
    return s;
  }

  get origin(): string {
    return this.#origin;
  }

  async stop(): Promise<void> {
    this.#server.closeAllConnections();
    await new Promise<void>((resolve) =>
      this.#server.close(() => {
        resolve();
      }),
    );
  }

  async #handle(req: IncomingMessage, res: ServerResponse): Promise<void> {
    const chunks: Buffer[] = [];
    for await (const c of req) chunks.push(c as Buffer); // request bodies arrive as Buffers
    const body = Buffer.concat(chunks).toString('utf8');
    const url = new URL(req.url ?? '/', this.#origin);
    this.requests.push({
      method: req.method ?? 'GET',
      url: `${url.pathname}${url.search}`,
      authorization: req.headers.authorization,
      body,
    });
    if (this.delayMs > 0) await new Promise((r) => setTimeout(r, this.delayMs));
    if (res.destroyed) return;
    const send = (status: number, data: unknown, headers: Record<string, string> = {}): void => {
      res.writeHead(status, { 'content-type': 'application/json', ...headers });
      res.end(typeof data === 'string' ? data : JSON.stringify(data));
    };
    for (const [suffix, fn] of this.overrides) {
      if (url.pathname.endsWith(suffix)) {
        fn(res);
        return;
      }
    }
    if (req.headers.authorization !== `Bearer ${serverToken}`) {
      send(401, { message: '401 Unauthorized' });
      return;
    }
    const path = decodeURIComponent(url.pathname.replace(/^\/api\/v4\//, ''));
    const data = body === '' ? {} : (JSON.parse(body) as Record<string, unknown>); // adapter sends JSON
    const m = req.method ?? 'GET';
    if (path === 'user') {
      send(200, payload('user'));
      return;
    }
    const repo = /^projects\/acme\/platform\/app(?:\/(.*))?$/.exec(path);
    if (repo === null) {
      send(404, { message: '404 Project Not Found' });
      return;
    }
    const rest = repo[1] ?? '';
    if (rest === '') {
      send(200, payload('project'));
      return;
    }
    if (rest === 'merge_requests' && m === 'GET') {
      send(200, [...this.mrs.values()], { 'x-next-page': '' });
      return;
    }
    if (rest === 'merge_requests' && m === 'POST') {
      const dup = [...this.mrs.values()].some(
        (x) => x.state === 'opened' && x['source_branch'] === data['source_branch'],
      );
      if (dup) {
        send(409, {
          message: ['Another open merge request already exists for this source branch: !7'],
        });
        return;
      }
      const iid = Math.max(...this.mrs.keys()) + 1;
      const title = String(data['title']);
      const mr: Mr = {
        ...obj('mr-open'),
        iid,
        title,
        draft: /^draft:/i.test(title),
        state: 'opened',
        sha: 'e'.repeat(40),
        source_branch: data['source_branch'],
        target_branch: data['target_branch'],
        description: data['description'],
        web_url: `${this.#origin}/acme/platform/app/-/merge_requests/${String(iid)}`,
      };
      this.mrs.set(iid, mr);
      send(201, mr);
      return;
    }
    const one = /^merge_requests\/(\d+)(?:\/(\w+))?$/.exec(rest);
    if (one !== null) {
      const mr = this.mrs.get(Number(one[1]));
      if (mr === undefined) {
        send(404, { message: '404 Merge Request Not Found' });
        return;
      }
      if (one[2] === undefined) {
        send(200, mr);
        return;
      }
      if (one[2] === 'approvals') {
        send(200, { approved_by: [], approvals_left: 1 });
        return;
      }
      if (one[2] === 'raw_diffs') {
        res.writeHead(200, { 'content-type': 'text/plain' });
        res.end('diff --git a/f b/f\n--- a/f\n+++ b/f\n@@ -1 +1 @@\n-a\n+b\n');
        return;
      }
      if (one[2] === 'merge' && m === 'PUT') {
        if (typeof data['sha'] === 'string' && data['sha'] !== mr.sha) {
          send(409, { message: 'SHA does not match HEAD of source branch' });
          return;
        }
        mr.state = 'merged';
        mr['merge_commit_sha'] = 'f'.repeat(40);
        send(200, mr);
        return;
      }
    }
    if (rest === 'issues' && m === 'GET') {
      send(200, [...this.issues.values()], { 'x-next-page': '' });
      return;
    }
    if (rest === 'issues' && m === 'POST') {
      if ((typeof data['title'] === 'string' ? data['title'] : '').trim() === '') {
        send(400, { message: 'title is missing' });
        return;
      }
      const iid = Math.max(...this.issues.keys()) + 1;
      const issue = {
        ...obj('issue'),
        iid,
        title: data['title'],
        description: data['description'],
        state: 'opened',
      };
      this.issues.set(iid, issue);
      send(201, issue);
      return;
    }
    const iss = /^issues\/(\d+)$/.exec(rest);
    if (iss !== null) {
      const issue = this.issues.get(Number(iss[1]));
      if (issue === undefined) {
        send(404, { message: '404 Not found' });
        return;
      }
      if (m === 'PUT') {
        if (typeof data['title'] === 'string') issue['title'] = data['title'];
        if (data['state_event'] === 'close') issue['state'] = 'closed';
        if (data['state_event'] === 'reopen') issue['state'] = 'opened';
      }
      send(200, issue);
      return;
    }
    if (rest === `repository/commits/b3f0c2a9d4e5f60718293a4b5c6d7e8f90a1b2c3`) {
      send(200, { id: 'b3f0c2a9d4e5f60718293a4b5c6d7e8f90a1b2c3' });
      return;
    }
    if (rest.endsWith('/statuses')) {
      send(200, payload('statuses'), { 'x-next-page': '' });
      return;
    }
    if (rest === 'pipelines') {
      send(200, []);
      return;
    }
    if (rest === 'templates/merge_requests') {
      send(200, []);
      return;
    }
    send(404, { message: '404 Not Found' });
  }
}
