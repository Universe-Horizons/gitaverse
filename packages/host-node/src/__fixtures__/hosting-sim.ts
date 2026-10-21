/**
 * A mocked hosting network for the e2e tests: small GitHub REST and GitLab v4 simulators with
 * recorded-shape payloads (pull requests / merge requests, issues, users, projects) behind an
 * undici `MockAgent` with network access disabled, so nothing leaves the process. The
 * `HttpClientPort` handed to `createCore` (`overrides.http`) sends every request through that
 * agent. Tokens are obviously fake.
 *
 * Both simulators paginate (`Link: rel="next"` for GitHub, `x-next-page` for GitLab), record
 * every request and can be told to fail the next matching requests (rate limits).
 */
import { MockAgent, request as undiciRequest } from 'undici';

import { AppError, err, ok, type AsyncResult, type CallOptions } from '@git-averse/kernel';
import type { HttpClientPort, HttpRequest, HttpResponse } from '@git-averse/ports';

export const githubToken = 'ghp_FAKEe2eTOKENfakeE2Etoken000001';
export const gitlabToken = 'glpat-FAKE-e2e-token-0001';

/** A request as a simulator sees it. */
export interface SimRequest {
  readonly method: string;
  readonly url: URL;
  readonly headers: Readonly<Record<string, string>>;
  readonly body: string | undefined;
}

/** A simulator's answer. */
export interface SimResponse {
  readonly status: number;
  readonly headers?: Readonly<Record<string, string>>;
  readonly body: unknown;
}

/** One scripted failure: answered instead of the normal response for matching requests. */
interface Failure {
  readonly match: (r: SimRequest) => boolean;
  readonly response: SimResponse;
  remaining: number;
}

/** Shared behaviour of the simulators: request log, scripted failures, authorization. */
abstract class Simulator {
  readonly requests: { method: string; path: string; authorized: boolean }[] = [];
  readonly #failures: Failure[] = [];

  constructor(readonly token: string) {}

  /** The next `times` requests matching `match` get `response`. */
  failNext(match: (r: SimRequest) => boolean, response: SimResponse, times = 1): void {
    this.#failures.push({ match, response, remaining: times });
  }

  handle(r: SimRequest): SimResponse {
    const authorized = r.headers['authorization'] === `Bearer ${this.token}`;
    this.requests.push({ method: r.method, path: `${r.url.pathname}${r.url.search}`, authorized });
    const failure = this.#failures.find((f) => f.remaining > 0 && f.match(r));
    if (failure !== undefined) {
      failure.remaining--;
      return failure.response;
    }
    if (!authorized) return { status: 401, body: { message: 'Bad credentials' } };
    return this.route(r);
  }

  protected abstract route(r: SimRequest): SimResponse;
}

/** `per_page` items of `items` starting at `page` (1-based). */
function slice<T>(
  items: readonly T[],
  url: URL,
  defaultPerPage = 30,
): { page: T[]; next: number | null } {
  const perPage = Number(url.searchParams.get('per_page') ?? defaultPerPage);
  const page = Number(url.searchParams.get('page') ?? '1');
  const start = (page - 1) * perPage;
  const out = items.slice(start, start + perPage);
  return { page: out, next: start + perPage < items.length ? page + 1 : null };
}

const sha = (n: number): string => n.toString(16).padStart(2, '0').repeat(20).slice(0, 40);

// ---------------------------------------------------------------------------------------------
// GitHub (api.github.com)
// ---------------------------------------------------------------------------------------------

const ghUser = (login: string): Record<string, unknown> => ({
  login,
  id: login.length * 1000,
  avatar_url: `https://avatars.githubusercontent.com/u/${String(login.length * 1000)}?v=4`,
  type: 'User',
});

function ghRepo(owner: string, name: string): Record<string, unknown> {
  return {
    id: 1296269,
    name,
    full_name: `${owner}/${name}`,
    owner: ghUser(owner),
    private: false,
    html_url: `https://github.com/${owner}/${name}`,
    description: 'Example repository',
    fork: false,
    pushed_at: '2025-06-01T12:00:00Z',
    updated_at: '2025-05-30T12:00:00Z',
    clone_url: `https://github.com/${owner}/${name}.git`,
    ssh_url: `git@github.com:${owner}/${name}.git`,
    default_branch: 'main',
  };
}

function ghPull(n: number, head: string, base = 'main', title = `Pull ${String(n)}`) {
  const repo = ghRepo('acme', 'app');
  return {
    number: n,
    state: 'open',
    title,
    body: `Body of ${String(n)}`,
    draft: false,
    user: ghUser('ann'),
    html_url: `https://github.com/acme/app/pull/${String(n)}`,
    head: { ref: head, sha: sha(n), repo },
    base: { ref: base, sha: sha(200), repo },
    labels: [{ name: 'enhancement' }],
    assignees: [],
    requested_reviewers: [],
    mergeable: null,
    created_at: '2025-05-01T10:00:00Z',
    updated_at: '2025-05-02T10:00:00Z',
    merged_at: null,
  };
}

function ghIssue(n: number, title: string) {
  return {
    number: n,
    state: 'open',
    title,
    body: '',
    user: ghUser('bob'),
    html_url: `https://github.com/acme/app/issues/${String(n)}`,
    labels: [{ name: 'bug' }],
    assignees: [],
    created_at: '2025-04-01T10:00:00Z',
    updated_at: '2025-04-02T10:00:00Z',
  };
}

/** GitHub REST for the repository `acme/app` and the user `ann`. */
export class GithubSim extends Simulator {
  readonly origin = 'https://api.github.com';
  readonly pulls: Record<string, unknown>[] = [];
  readonly issues: Record<string, unknown>[] = [];

  constructor() {
    super(githubToken);
    // 5 open pull requests (newest first, as `sort=created&direction=desc` asks).
    for (let n = 15; n >= 11; n--) this.pulls.push(ghPull(n, `feature/f${String(n)}`));
    this.issues.push(ghIssue(7, 'Crash on start'), ghIssue(6, 'Slow graph'));
    // The issues endpoint also returns pull requests; the adapter must filter them out.
    this.issues.push({ ...ghIssue(15, 'Pull 15'), pull_request: { url: 'x' } });
  }

  protected route(r: SimRequest): SimResponse {
    const path = r.url.pathname;
    const json = { 'content-type': 'application/json; charset=utf-8' };
    const paged = (items: readonly unknown[]): SimResponse => {
      const { page, next } = slice(items, r.url);
      const headers: Record<string, string> = { ...json };
      if (next !== null) {
        const u = new URL(r.url.href);
        u.searchParams.set('page', String(next));
        headers['link'] = `<${u.href}>; rel="next"`;
      }
      return { status: 200, headers, body: page };
    };
    if (r.method === 'GET' && path === '/user') {
      return { status: 200, headers: json, body: { ...ghUser('ann'), name: 'Ann A' } };
    }
    if (r.method === 'GET' && path === '/repos/acme/app') {
      return { status: 200, headers: json, body: ghRepo('acme', 'app') };
    }
    if (path === '/repos/acme/app/pulls' && r.method === 'GET') return paged(this.pulls);
    if (path === '/repos/acme/app/pulls' && r.method === 'POST') {
      const req = JSON.parse(r.body ?? '{}') as Record<string, unknown>;
      const n = 16 + this.pulls.length - 5;
      const pr = {
        ...ghPull(n, String(req['head']), String(req['base']), String(req['title'])),
        body: req['body'],
        draft: req['draft'] === true,
      };
      this.pulls.unshift(pr);
      return { status: 201, headers: json, body: pr };
    }
    if (path === '/repos/acme/app/issues' && r.method === 'GET') return paged(this.issues);
    return { status: 404, headers: json, body: { message: 'Not Found' } };
  }
}

// ---------------------------------------------------------------------------------------------
// GitLab (gitlab.com/api/v4)
// ---------------------------------------------------------------------------------------------

const glUser = (id: number, username: string, name: string) => ({
  id,
  username,
  name,
  state: 'active',
  avatar_url: null,
  web_url: `https://gitlab.com/${username}`,
});

const glProject = {
  id: 42,
  description: 'The app',
  name: 'app',
  name_with_namespace: 'Acme / app',
  path: 'app',
  path_with_namespace: 'acme/app',
  created_at: '2023-05-01T10:00:00.000Z',
  default_branch: 'main',
  visibility: 'private',
  ssh_url_to_repo: 'git@gitlab.com:acme/app.git',
  http_url_to_repo: 'https://gitlab.com/acme/app.git',
  web_url: 'https://gitlab.com/acme/app',
  last_activity_at: '2024-03-05T12:30:45.123Z',
  namespace: { id: 7, name: 'acme', path: 'acme', kind: 'group', full_path: 'acme' },
};

function glMr(iid: number, source: string, title = `MR ${String(iid)}`, target = 'main') {
  return {
    id: 9000 + iid,
    iid,
    project_id: 42,
    title,
    description: `Description ${String(iid)}`,
    state: 'opened',
    created_at: '2024-03-01T08:00:00.000Z',
    updated_at: '2024-03-02T09:15:30.500Z',
    merged_at: null,
    closed_at: null,
    target_branch: target,
    source_branch: source,
    source_project_id: 42,
    target_project_id: 42,
    labels: ['backend'],
    draft: false,
    work_in_progress: false,
    assignees: [],
    reviewers: [],
    author: glUser(1, 'ann', 'Ann A'),
    sha: sha(iid),
    merge_status: 'can_be_merged',
    detailed_merge_status: 'mergeable',
    has_conflicts: false,
    web_url: `https://gitlab.com/acme/app/-/merge_requests/${String(iid)}`,
    diff_refs: { base_sha: sha(201), head_sha: sha(iid), start_sha: sha(202) },
  };
}

function glIssue(iid: number, title: string) {
  return {
    id: 5000 + iid,
    iid,
    project_id: 42,
    title,
    description: '',
    state: 'opened',
    created_at: '2024-02-10T10:00:00Z',
    updated_at: '2024-02-11T11:00:00Z',
    labels: ['bug'],
    assignees: [],
    author: glUser(2, 'bob', 'Bob'),
    web_url: `https://gitlab.com/acme/app/-/issues/${String(iid)}`,
  };
}

/** GitLab v4 for the project `acme/app` and the user `ann`. */
export class GitlabSim extends Simulator {
  readonly origin = 'https://gitlab.com';
  readonly mrs: Record<string, unknown>[] = [];
  readonly issues: Record<string, unknown>[] = [];

  constructor() {
    super(gitlabToken);
    for (let iid = 5; iid >= 1; iid--) this.mrs.push(glMr(iid, `topic-${String(iid)}`));
    this.issues.push(glIssue(3, 'Retries missing'));
  }

  protected route(r: SimRequest): SimResponse {
    const json = { 'content-type': 'application/json' };
    const path = decodeURIComponent(r.url.pathname).replace(/^\/api\/v4\//, '');
    const paged = (items: readonly unknown[]): SimResponse => {
      const { page, next } = slice(items, r.url, 20);
      return {
        status: 200,
        headers: { ...json, 'x-next-page': next === null ? '' : String(next) },
        body: page,
      };
    };
    if (r.method === 'GET' && path === 'user') {
      return { status: 200, headers: json, body: glUser(1, 'ann', 'Ann A') };
    }
    const m = /^projects\/acme\/app(?:\/(.*))?$/.exec(path);
    if (m === null)
      return { status: 404, headers: json, body: { message: '404 Project Not Found' } };
    const rest = m[1] ?? '';
    if (rest === '' && r.method === 'GET') return { status: 200, headers: json, body: glProject };
    if (rest === 'merge_requests' && r.method === 'GET') return paged(this.mrs);
    if (rest === 'merge_requests' && r.method === 'POST') {
      const req = JSON.parse(r.body ?? '{}') as Record<string, unknown>;
      const iid = 6 + this.mrs.length - 5;
      const mr = {
        ...glMr(
          iid,
          String(req['source_branch']),
          String(req['title']),
          String(req['target_branch']),
        ),
        description: req['description'],
      };
      this.mrs.unshift(mr);
      return { status: 201, headers: json, body: mr };
    }
    if (rest === 'issues' && r.method === 'GET') return paged(this.issues);
    if (rest === 'templates/merge_requests') return { status: 200, headers: json, body: [] };
    return { status: 404, headers: json, body: { message: '404 Not Found' } };
  }
}

// ---------------------------------------------------------------------------------------------
// The HTTP client over a MockAgent
// ---------------------------------------------------------------------------------------------

/** `HttpClientPort` over undici with the given dispatcher (a `MockAgent` here). */
class MockedHttp implements HttpClientPort {
  readonly #agent: MockAgent;

  constructor(agent: MockAgent) {
    this.#agent = agent;
  }

  async request(req: HttpRequest, o?: CallOptions): AsyncResult<HttpResponse> {
    const headers: Record<string, string> = {};
    for (const [k, v] of Object.entries(req.headers ?? {})) headers[k] = String(v);
    try {
      const res = await undiciRequest(req.url, {
        method: req.method,
        headers,
        ...(req.body === undefined ? {} : { body: req.body }),
        dispatcher: this.#agent,
        ...(o?.signal === undefined ? {} : { signal: o.signal }),
        maxRedirections: 0,
      });
      const body = new Uint8Array(await res.body.arrayBuffer());
      const out: Record<string, string> = {};
      for (const [k, v] of Object.entries(res.headers)) {
        out[k.toLowerCase()] = Array.isArray(v) ? v.join(', ') : (v ?? '');
      }
      return ok({ status: res.statusCode, headers: out, body, url: req.url });
    } catch (e: unknown) {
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

/** The mocked network: both simulators behind one `MockAgent` (no other host is reachable). */
export interface HostingNetwork {
  readonly http: HttpClientPort;
  readonly github: GithubSim;
  readonly gitlab: GitlabSim;
  dispose(): Promise<void>;
}

/** Mounts the simulators; every other origin fails (net connect is disabled). */
export function mockHostingNetwork(): HostingNetwork {
  const agent = new MockAgent();
  agent.disableNetConnect();
  const github = new GithubSim();
  const gitlab = new GitlabSim();
  for (const sim of [github, gitlab] as const) {
    agent
      .get(sim.origin)
      .intercept({ path: () => true, method: () => true })
      .reply((opts) => {
        const url = new URL(opts.path, sim.origin);
        const headers: Record<string, string> = {};
        const raw = opts.headers as Record<string, string | string[]> | undefined;
        for (const [k, v] of Object.entries(raw ?? {})) {
          headers[k.toLowerCase()] = Array.isArray(v) ? v.join(', ') : v;
        }
        const res = sim.handle({
          method: opts.method,
          url,
          headers,
          body: typeof opts.body === 'string' ? opts.body : undefined,
        });
        return {
          statusCode: res.status,
          data: typeof res.body === 'string' ? res.body : JSON.stringify(res.body),
          responseOptions: { headers: { ...res.headers } },
        };
      })
      .persist();
  }
  return { http: new MockedHttp(agent), github, gitlab, dispose: () => agent.close() };
}
