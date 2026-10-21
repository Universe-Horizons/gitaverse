/**
 * A recorded-shape GitLab server for MockAgent: answers the exchanges the shared provider
 * contract performs, from the payload files, for gitlab.com and for a self-managed instance with
 * a relative URL root. The router checks the credentials the adapter sends.
 */
import { MockAgent } from 'undici';

import { payloadText } from './load.js';

export interface RecordedOptions {
  /** `https://gitlab.com` or `https://git.corp.example:8443`. */
  readonly origin: string;
  /** `''` or `/gitlab` (relative URL root). */
  readonly root: string;
  readonly token: string;
}

export const rateLimitedToken = 'glpat-FAKE-ratelimited';
export const badToken = 'glpat-FAKE-revoked';

const sha = 'b3f0c2a9d4e5f60718293a4b5c6d7e8f90a1b2c3';
const project = 'projects/acme%2Fplatform%2Fapp';

interface Answer {
  readonly status: number;
  readonly body: string;
  readonly headers?: Record<string, string>;
}

const j = (status: number, body: unknown, headers: Record<string, string> = {}): Answer => ({
  status,
  body: typeof body === 'string' ? body : JSON.stringify(body),
  headers: { 'content-type': 'application/json', ...headers },
});

export const rawDiff = `diff --git a/src/a.ts b/src/a.ts
index 83db48f..bf2a2c1 100644
--- a/src/a.ts
+++ b/src/a.ts
@@ -1 +1 @@
-old
+new
`;

/** The mock server; `agent.get(origin)` is already intercepted. */
export function recordedGitlab(opts: RecordedOptions): MockAgent {
  const agent = new MockAgent();
  agent.disableNetConnect();
  const web = `${opts.origin}${opts.root}`;
  const text = (name: string): string => payloadText(name).replaceAll('https://gitlab.com', web);
  const prefix = `${opts.root}/api/v4/`;

  const route = (method: string, url: URL, auth: string | undefined): Answer => {
    const p = url.pathname.slice(prefix.length);
    const q = url.searchParams;
    if (auth === `Bearer ${badToken}`) return j(401, { message: '401 Unauthorized' });
    if (auth === `Bearer ${rateLimitedToken}`) {
      return j(429, { message: 'Retry later' }, { 'retry-after': '30', 'ratelimit-limit': '2000' });
    }
    if (method !== 'GET') return j(405, { message: '405 Method Not Allowed' });
    if (p === 'user') {
      return auth === undefined ? j(401, { message: '401 Unauthorized' }) : j(200, text('user'));
    }
    if (p === project) return j(200, text('project'));
    if (p.startsWith('projects/acme%2Fplatform%2Fmissing'))
      return j(404, { message: '404 Project Not Found' });
    if (!p.startsWith(`${project}/`)) return j(404, { message: '404 Not Found' });
    const rest = p.slice(project.length + 1);
    if (rest === 'merge_requests') {
      const state = q.get('state');
      if (state === 'all' && q.get('per_page') === '1') {
        return q.get('page') === '2'
          ? j(200, `[${text('mr-merged')}]`, { 'x-page': '2', 'x-next-page': '' })
          : j(200, `[${text('mr-open')}]`, { 'x-page': '1', 'x-next-page': '2' });
      }
      return j(200, `[${text('mr-open')}]`, { 'x-page': '1', 'x-next-page': '' });
    }
    if (rest === 'merge_requests/7') return j(200, text('mr-open'));
    if (rest === 'merge_requests/7/approvals')
      return j(200, { approved_by: [], approvals_left: 1 });
    if (rest === 'merge_requests/7/raw_diffs')
      return { status: 200, body: rawDiff, headers: { 'content-type': 'text/plain' } };
    if (rest.startsWith('merge_requests/'))
      return j(404, { message: '404 Merge Request Not Found' });
    if (rest === 'issues') return j(200, `[${text('issue')}]`, { 'x-next-page': '' });
    if (rest === 'issues/3') return j(200, text('issue'));
    if (rest.startsWith('issues/')) return j(404, { message: '404 Not found' });
    if (rest === `repository/commits/${sha}`) return j(200, { id: sha, short_id: sha.slice(0, 8) });
    if (rest === `repository/commits/${sha}/statuses`)
      return j(200, text('statuses'), { 'x-next-page': '' });
    if (rest === 'pipelines') {
      return j(200, [
        { id: 9, sha, status: 'running', web_url: `${web}/acme/platform/app/-/pipelines/9` },
      ]);
    }
    if (rest === 'templates/merge_requests') return j(200, []);
    return j(404, { message: '404 Not Found' });
  };

  agent
    .get(opts.origin)
    .intercept({ path: (p: string) => p.startsWith(prefix), method: () => true })
    .reply((req) => {
      const headers = req.headers as Record<string, string> | undefined;
      const url = new URL(req.path, opts.origin);
      const a = route(req.method, url, headers?.['authorization']);
      return { statusCode: a.status, data: a.body, responseOptions: { headers: a.headers ?? {} } };
    })
    .persist();
  return agent;
}
