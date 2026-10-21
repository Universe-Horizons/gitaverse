/**
 * A recorded-payload GitHub simulator: realistic REST and GraphQL payloads for one repository
 * (`acme/app`) behind a pure request handler. It serves github.com (`/`) and GitHub Enterprise
 * Server (`/api/v3`) layouts, and is mounted behind a `HttpClientPort` (direct) or an undici
 * `MockAgent` (integration tests). Tokens are obviously fake.
 */
export const TOKEN = 'ghp_FAKEtokenFAKEtokenFAKEtoken0001';
export const BAD_TOKEN = 'ghp_FAKEbadtokenFAKEbadtoken00002';
export const LIMITED_TOKEN = 'ghp_FAKElimitedFAKElimitedFAKE003';

export interface SimRequest {
  readonly method: string;
  readonly url: URL;
  readonly headers: Readonly<Record<string, string>>;
  readonly body: string | undefined;
}

export interface SimResponse {
  readonly status: number;
  readonly headers: Readonly<Record<string, string>>;
  readonly body: string;
}

export interface SimOptions {
  /** `''` for github.com, `/api/v3` for GHES. */
  readonly apiPrefix?: string;
  /** `/graphql` for github.com, `/api/graphql` for GHES. */
  readonly graphqlPath?: string;
  /** `https://api.github.com` or `https://ghe.example.com`; used in Link headers. */
  readonly origin: string;
  /** Web origin for `html_url`. */
  readonly web: string;
}

const text = (v: unknown): string => (typeof v === 'string' ? v : '');

const sha = (n: number): string => n.toString(16).padStart(2, '0').repeat(20).slice(0, 40);

export const user = (login: string): Record<string, unknown> => ({
  login,
  id: login.length * 1000,
  avatar_url: `https://avatars.githubusercontent.com/u/${login.length * 1000}?v=4`,
  type: 'User',
});

export function repoPayload(web: string, owner: string, name: string, extra: object = {}) {
  return {
    id: 1296269,
    name,
    full_name: `${owner}/${name}`,
    owner: user(owner),
    private: false,
    html_url: `${web}/${owner}/${name}`,
    description: 'Example repository',
    fork: false,
    pushed_at: '2025-06-01T12:00:00Z',
    updated_at: '2025-05-30T12:00:00Z',
    clone_url: `${web}/${owner}/${name}.git`,
    ssh_url: `git@${new URL(web).host}:${owner}/${name}.git`,
    default_branch: 'main',
    ...extra,
  };
}

interface Pr {
  number: number;
  title: string;
  body: string | null;
  state: 'open' | 'closed';
  draft: boolean;
  head: string;
  headRepo: string | null;
  headSha: string;
  merged: boolean;
  author: string;
  labels: string[];
}

interface Issue {
  number: number;
  title: string;
  body: string | null;
  state: 'open' | 'closed';
  labels: string[];
  assignees: string[];
  author: string;
}

export class GithubSimulator {
  readonly opts: SimOptions;
  readonly log: SimRequest[] = [];
  prs: Pr[] = [
    {
      number: 7,
      title: 'Add feature X',
      body: 'Body of 7',
      state: 'open',
      draft: false,
      head: 'feature-x',
      headRepo: 'acme/app',
      headSha: sha(0x6d),
      merged: false,
      author: 'octocat',
      labels: ['enhancement'],
    },
    {
      number: 6,
      title: 'Fix typo',
      body: null,
      state: 'open',
      draft: true,
      head: 'fix-typo',
      headRepo: 'hubot/app',
      headSha: sha(0x5c),
      merged: false,
      author: 'hubot',
      labels: [],
    },
    {
      number: 5,
      title: 'Old merged work',
      body: '',
      state: 'closed',
      draft: false,
      head: 'old-work',
      headRepo: 'acme/app',
      headSha: sha(0x4b),
      merged: true,
      author: 'octocat',
      labels: [],
    },
    {
      number: 4,
      title: 'Abandoned',
      body: '',
      state: 'closed',
      draft: false,
      head: 'abandoned',
      headRepo: null,
      headSha: sha(0x3a),
      merged: false,
      author: 'ghost-user',
      labels: ['wontfix'],
    },
  ];
  issues: Issue[] = [
    {
      number: 1,
      title: 'Crash on start',
      body: 'It crashes',
      state: 'open',
      labels: ['bug'],
      assignees: ['octocat'],
      author: 'hubot',
    },
    {
      number: 2,
      title: 'Docs typo',
      body: null,
      state: 'closed',
      labels: [],
      assignees: [],
      author: 'octocat',
    },
    {
      number: 3,
      title: 'Feature request: dark mode',
      body: 'Please',
      state: 'open',
      labels: ['enhancement', 'good first issue'],
      assignees: [],
      author: 'octocat',
    },
  ];
  keys: { id: number; title: string; key: string }[] = [];
  deletedRefs: string[] = [];
  /** Failures to inject: `METHOD /path-suffix` to a status. */
  failures = new Map<
    string,
    { status: number; headers?: Record<string, string>; body?: string; remaining: number }
  >();
  /** Pages of this size are served when `per_page` is larger (forces pagination in tests). */
  maxPerPage = 100;

  constructor(opts: SimOptions) {
    this.opts = opts;
  }

  fail(
    key: string,
    status: number,
    extra: { headers?: Record<string, string>; body?: string; times?: number } = {},
  ): void {
    this.failures.set(key, {
      status,
      ...(extra.headers === undefined ? {} : { headers: extra.headers }),
      ...(extra.body === undefined ? {} : { body: extra.body }),
      remaining: extra.times ?? 1,
    });
  }

  readonly handle = (req: SimRequest): SimResponse => {
    this.log.push(req);
    const res = this.#route(req);
    return res;
  };

  #json(status: number, body: unknown, headers: Record<string, string> = {}): SimResponse {
    return {
      status,
      headers: {
        'content-type': 'application/json; charset=utf-8',
        'x-ratelimit-remaining': '4999',
        ...headers,
      },
      body: JSON.stringify(body),
    };
  }

  #error(
    status: number,
    message: string,
    errors?: unknown[],
    headers: Record<string, string> = {},
  ): SimResponse {
    return this.#json(
      status,
      {
        message,
        documentation_url: 'https://docs.github.com/rest',
        ...(errors === undefined ? {} : { errors }),
      },
      headers,
    );
  }

  #auth(req: SimRequest): { login: string | null; error?: SimResponse } {
    const h = req.headers['authorization'];
    if (h === undefined) return { login: null };
    const token = h.replace(/^Bearer /, '');
    if (token === TOKEN) return { login: 'octocat' };
    if (token === LIMITED_TOKEN)
      return {
        login: null,
        error: this.#error(403, 'API rate limit exceeded for user ID 1.', undefined, {
          'x-ratelimit-remaining': '0',
          'x-ratelimit-reset': String(Math.floor(Date.now() / 1000) + 3000),
          'retry-after': '3000',
        }),
      };
    return { login: null, error: this.#error(401, 'Bad credentials') };
  }

  #paginate<T>(
    req: SimRequest,
    items: readonly T[],
  ): { slice: T[]; headers: Record<string, string> } {
    const perPage = Math.min(this.maxPerPage, Number(req.url.searchParams.get('per_page') ?? 30));
    const page = Number(req.url.searchParams.get('page') ?? 1);
    const slice = items.slice((page - 1) * perPage, page * perPage);
    const headers: Record<string, string> = {};
    const last = Math.max(1, Math.ceil(items.length / perPage));
    if (page < last) {
      const next = new URL(req.url);
      next.searchParams.set('page', String(page + 1));
      const lastUrl = new URL(req.url);
      lastUrl.searchParams.set('page', String(last));
      headers['link'] = `<${next.toString()}>; rel="next", <${lastUrl.toString()}>; rel="last"`;
    }
    return { slice, headers };
  }

  prPayload(p: Pr, full: boolean): Record<string, unknown> {
    const web = this.opts.web;
    const base = repoPayload(web, 'acme', 'app');
    const headRepo =
      p.headRepo === null
        ? null
        : repoPayload(
            web,
            ...(p.headRepo.split('/') as [string, string]),
            p.headRepo === 'acme/app' ? {} : { fork: true },
          );
    const out: Record<string, unknown> = {
      url: `${this.opts.origin}/repos/acme/app/pulls/${p.number}`,
      id: 1000 + p.number,
      number: p.number,
      state: p.state,
      draft: p.draft,
      title: p.title,
      body: p.body,
      user: p.author === 'ghost-user' ? null : user(p.author),
      html_url: `${web}/acme/app/pull/${p.number}`,
      created_at: '2025-05-01T10:00:00Z',
      updated_at: '2025-05-02T11:30:00Z',
      closed_at: p.state === 'closed' ? '2025-05-03T00:00:00Z' : null,
      merged_at: p.merged ? '2025-05-03T00:00:00Z' : null,
      labels: p.labels.map((name, i) => ({ id: i, name, color: 'ededed' })),
      assignees: p.number === 7 ? [user('hubot')] : [],
      requested_reviewers: p.number === 7 ? [user('monalisa')] : [],
      head: { label: `acme:${p.head}`, ref: p.head, sha: p.headSha, repo: headRepo },
      base: { label: 'acme:main', ref: 'main', sha: sha(0x11), repo: base },
    };
    if (full) {
      out['merged'] = p.merged;
      out['mergeable'] = p.state === 'open' ? (p.number === 6 ? null : true) : null;
    }
    return out;
  }

  issuePayload(i: Issue): Record<string, unknown> {
    return {
      number: i.number,
      title: i.title,
      body: i.body,
      state: i.state,
      user: user(i.author),
      html_url: `${this.opts.web}/acme/app/issues/${i.number}`,
      labels: i.labels.map((name, n) => ({ id: n, name })),
      assignees: i.assignees.map(user),
      created_at: '2025-04-01T10:00:00Z',
      updated_at: '2025-04-02T10:00:00Z',
    };
  }

  /** What `/issues` lists: issues and (as GitHub does) pull requests. */
  #allIssueEntries(): Record<string, unknown>[] {
    const prs = this.prs.map((p) => ({
      ...this.prPayload(p, false),
      pull_request: { url: `${this.opts.origin}/repos/acme/app/pulls/${p.number}` },
    }));
    return [...this.issues.map((i) => this.issuePayload(i)), ...prs];
  }

  #route(req: SimRequest): SimResponse {
    const { login, error } = this.#auth(req);
    if (error !== undefined) return error;
    const prefix = this.opts.apiPrefix ?? '';
    const graphql = this.opts.graphqlPath ?? '/graphql';
    let path = req.url.pathname;
    const key = `${req.method} ${path}`;
    for (const [k, f] of this.failures) {
      if (key.endsWith(k) && f.remaining > 0) {
        f.remaining--;
        return {
          status: f.status,
          headers: { 'content-type': 'application/json', ...(f.headers ?? {}) },
          body: f.body ?? JSON.stringify({ message: `injected ${String(f.status)}` }),
        };
      }
    }
    if (path === graphql && req.method === 'POST') return this.#graphql(req, login);
    if (!path.startsWith(prefix + '/') && prefix !== '') return this.#error(404, 'Not Found');
    path = path.slice(prefix.length);
    const body =
      req.body === undefined || req.body === ''
        ? {}
        : (JSON.parse(req.body) as Record<string, unknown>);
    const web = this.opts.web;
    const seg = path.split('/').filter((s) => s !== '');

    if (path === '/user' && req.method === 'GET') {
      return login === null
        ? this.#error(401, 'Requires authentication')
        : this.#json(200, { ...user(login), name: 'The Octocat' });
    }
    if (path === '/user/repos') {
      if (login === null) return this.#error(401, 'Requires authentication');
      const all = [
        repoPayload(web, 'octocat', 'hello-world'),
        repoPayload(web, 'octocat', 'spoon-knife'),
        repoPayload(web, 'acme', 'app'),
      ];
      const { slice, headers } = this.#paginate(req, all);
      return this.#json(200, slice, headers);
    }
    if (seg[0] === 'orgs' && seg[2] === 'repos') {
      if (seg[1] !== 'acme') return this.#error(404, 'Not Found');
      const { slice, headers } = this.#paginate(req, [
        repoPayload(web, 'acme', 'app'),
        repoPayload(web, 'acme', 'tools'),
      ]);
      return this.#json(200, slice, headers);
    }
    if (seg[0] === 'users' && seg[2] === 'repos') {
      const { slice, headers } = this.#paginate(req, [repoPayload(web, seg[1] ?? '', 'dotfiles')]);
      return this.#json(200, slice, headers);
    }
    if (path === '/search/repositories') {
      const { slice, headers } = this.#paginate(req, [repoPayload(web, 'octocat', 'hello-world')]);
      return this.#json(200, { total_count: 1, incomplete_results: false, items: slice }, headers);
    }
    if (path === '/user/keys' && req.method === 'POST') {
      if (login === null) return this.#error(401, 'Requires authentication');
      const key = String(body['key']);
      if (this.keys.some((k) => k.key === key))
        return this.#error(422, 'Validation Failed', [
          { resource: 'PublicKey', code: 'custom', field: 'key', message: 'key is already in use' },
        ]);
      const k = { id: 100 + this.keys.length, title: String(body['title']), key };
      this.keys.push(k);
      return this.#json(201, { id: k.id, title: k.title, key });
    }
    if (path === '/user/repos' || path === '/repos') return this.#error(404, 'Not Found');
    if (path === '/search/issues') return this.#search(req);

    if (seg[0] !== 'repos' || seg[1] === undefined || seg[2] === undefined)
      return this.#error(404, 'Not Found');
    if (`${seg[1]}/${seg[2]}`.toLowerCase() !== 'acme/app') return this.#error(404, 'Not Found');
    const rest = seg.slice(3);
    const head = rest[0];

    if (rest.length === 0 && req.method === 'GET')
      return this.#json(200, repoPayload(web, 'acme', 'app', { parent: undefined }));
    if (head === 'forks') {
      if (req.method === 'POST') {
        if (login === null) return this.#error(401, 'Requires authentication');
        return this.#json(
          202,
          repoPayload(
            web,
            typeof body['organization'] === 'string' ? body['organization'] : login,
            typeof body['name'] === 'string' ? body['name'] : 'app',
            { fork: true, parent: repoPayload(web, 'acme', 'app') },
          ),
        );
      }
      const { slice, headers } = this.#paginate(req, [
        repoPayload(web, 'hubot', 'app', { fork: true, parent: repoPayload(web, 'acme', 'app') }),
      ]);
      return this.#json(200, slice, headers);
    }
    if (head === 'pulls') return this.#pulls(req, rest, body, login);
    if (head === 'issues') return this.#issues(req, rest, body, login);
    if (head === 'commits') return this.#commits(rest);
    if (head === 'contents') return this.#contents(req, rest);
    if (head === 'git' && rest[1] === 'refs' && req.method === 'DELETE') {
      this.deletedRefs.push(rest.slice(3).join('/'));
      return { status: 204, headers: {}, body: '' };
    }
    return this.#error(404, 'Not Found');
  }

  #pulls(
    req: SimRequest,
    rest: string[],
    body: Record<string, unknown>,
    login: string | null,
  ): SimResponse {
    const q = req.url.searchParams;
    if (rest.length === 1) {
      if (req.method === 'POST') {
        if (login === null) return this.#error(401, 'Requires authentication');
        const headRef = String(body['head']);
        const branch = headRef.includes(':') ? (headRef.split(':')[1] ?? '') : headRef;
        if (this.prs.some((p) => p.state === 'open' && p.head === branch))
          return this.#error(422, 'Validation Failed', [
            {
              resource: 'PullRequest',
              code: 'custom',
              message: `A pull request already exists for acme:${branch}.`,
            },
          ]);
        const n =
          Math.max(...this.prs.map((p) => p.number), ...this.issues.map((i) => i.number)) + 1;
        const pr: Pr = {
          number: n,
          title: String(body['title']),
          body: text(body['body']),
          state: 'open',
          draft: body['draft'] === true,
          head: branch,
          headRepo: 'acme/app',
          headSha: sha(0x70 + n),
          merged: false,
          author: login,
          labels: [],
        };
        this.prs.unshift(pr);
        return this.#json(201, this.prPayload(pr, true));
      }
      const state = q.get('state') ?? 'open';
      let list = this.prs.filter(
        (p) => state === 'all' || (state === 'open' ? p.state === 'open' : p.state === 'closed'),
      );
      const headQ = q.get('head');
      if (headQ !== null)
        list = list.filter((p) => `${(p.headRepo ?? 'x/x').split('/')[0]}:${p.head}` === headQ);
      const baseQ = q.get('base');
      if (baseQ !== null && baseQ !== 'main') list = [];
      const { slice, headers } = this.#paginate(req, list);
      return this.#json(
        200,
        slice.map((p) => this.prPayload(p, false)),
        headers,
      );
    }
    const n = Number(rest[1]);
    const pr = this.prs.find((p) => p.number === n);
    if (pr === undefined) return this.#error(404, 'Not Found');
    if (rest.length === 2 && req.method === 'GET') {
      if ((req.headers['accept'] ?? '').includes('diff'))
        return {
          status: 200,
          headers: { 'content-type': 'application/vnd.github.v3.diff' },
          body: `diff --git a/f.txt b/f.txt\nindex 1..2 100644\n--- a/f.txt\n+++ b/f.txt\n@@ -1 +1 @@\n-héllo\n+wörld\n`,
        };
      return this.#json(200, this.prPayload(pr, true));
    }
    if (rest[2] === 'merge' && req.method === 'PUT') {
      if (login === null) return this.#error(401, 'Requires authentication');
      if (pr.state !== 'open' || pr.draft) return this.#error(405, 'Pull Request is not mergeable');
      if (typeof body['sha'] === 'string' && body['sha'] !== pr.headSha)
        return this.#error(409, 'Head branch was modified. Review and try the merge again.');
      pr.state = 'closed';
      pr.merged = true;
      return this.#json(200, {
        sha: sha(0xaa),
        merged: true,
        message: 'Pull Request successfully merged',
      });
    }
    if (rest[2] === 'requested_reviewers' && req.method === 'POST')
      return this.#json(201, this.prPayload(pr, true));
    if (rest[2] === 'reviews' && req.method === 'POST') {
      if (login === null) return this.#error(401, 'Requires authentication');
      const event = String(body['event']);
      if (event !== 'APPROVE' && text(body['body']) === '' && !Array.isArray(body['comments']))
        return this.#error(422, 'Validation Failed');
      return this.#json(200, {
        id: 8000 + n,
        state: event,
        html_url: `${this.opts.web}/acme/app/pull/${n}#pullrequestreview-${8000 + n}`,
      });
    }
    return this.#error(404, 'Not Found');
  }

  #issues(
    req: SimRequest,
    rest: string[],
    body: Record<string, unknown>,
    login: string | null,
  ): SimResponse {
    const q = req.url.searchParams;
    if (rest.length === 1) {
      if (req.method === 'POST') {
        if (login === null) return this.#error(401, 'Requires authentication');
        const title = text(body['title']);
        if (title.trim() === '')
          return this.#error(422, 'Validation Failed', [
            { resource: 'Issue', code: 'missing_field', field: 'title' },
          ]);
        const n =
          Math.max(...this.prs.map((p) => p.number), ...this.issues.map((i) => i.number)) + 1;
        const issue: Issue = {
          number: n,
          title,
          body: text(body['body']),
          state: 'open',
          labels: (body['labels'] as string[] | undefined) ?? [],
          assignees: (body['assignees'] as string[] | undefined) ?? [],
          author: login,
        };
        this.issues.push(issue);
        return this.#json(201, this.issuePayload(issue));
      }
      const state = q.get('state') ?? 'open';
      let entries = this.#allIssueEntries().filter((e) => state === 'all' || e['state'] === state);
      const labels = q.get('labels');
      if (labels !== null) {
        const want = labels.split(',');
        entries = entries.filter((e) =>
          want.every((l) => (e['labels'] as { name: string }[]).some((x) => x.name === l)),
        );
      }
      const assignee = q.get('assignee');
      if (assignee !== null)
        entries = entries.filter((e) =>
          (e['assignees'] as { login: string }[]).some((a) => a.login === assignee),
        );
      const creator = q.get('creator');
      if (creator !== null)
        entries = entries.filter((e) => (e['user'] as { login: string } | null)?.login === creator);
      const { slice, headers } = this.#paginate(req, entries);
      return this.#json(200, slice, headers);
    }
    const n = Number(rest[1]);
    const entry = this.#allIssueEntries().find((e) => e['number'] === n);
    const issue = this.issues.find((i) => i.number === n);
    if (entry === undefined) return this.#error(404, 'Not Found');
    if (req.method === 'PATCH') {
      if (login === null) return this.#error(401, 'Requires authentication');
      if (issue === undefined) return this.#json(200, entry);
      if (typeof body['title'] === 'string') issue.title = body['title'];
      if (typeof body['body'] === 'string') issue.body = body['body'];
      if (body['state'] === 'open' || body['state'] === 'closed') issue.state = body['state'];
      if (Array.isArray(body['labels'])) issue.labels = body['labels'] as string[];
      if (Array.isArray(body['assignees'])) issue.assignees = body['assignees'] as string[];
      return this.#json(200, this.issuePayload(issue));
    }
    return this.#json(200, entry);
  }

  #search(req: SimRequest): SimResponse {
    const q = req.url.searchParams.get('q') ?? '';
    const wantsPr = q.includes('is:pr');
    let items: Record<string, unknown>[] = wantsPr
      ? this.prs.map((p) => ({ ...this.prPayload(p, false), pull_request: {} }))
      : this.issues.map((i) => this.issuePayload(i));
    const state = /is:(open|closed|merged)/.exec(q)?.[1];
    if (state === 'merged') items = items.filter((e) => e['merged_at'] !== null);
    else if (state !== undefined) items = items.filter((e) => e['state'] === state);
    if (q.includes('is:unmerged')) items = items.filter((e) => e['merged_at'] === null);
    const author = /author:(\S+)/.exec(q)?.[1];
    if (author !== undefined)
      items = items.filter((e) => (e['user'] as { login: string } | null)?.login === author);
    const text = q
      .split(' ')
      .filter((t) => !t.includes(':') && t !== '')
      .join(' ');
    if (text !== '')
      items = items.filter((e) => String(e['title']).toLowerCase().includes(text.toLowerCase()));
    const { slice, headers } = this.#paginate(req, items);
    return this.#json(
      200,
      { total_count: items.length, incomplete_results: false, items: slice },
      headers,
    );
  }

  #commits(rest: string[]): SimResponse {
    const ref = decodeURIComponent(rest[1] ?? '');
    const known = this.prs.find((p) => p.headSha === ref || p.head === ref);
    if (known === undefined && ref !== 'main')
      return this.#error(422, 'No commit found for SHA: ' + ref);
    const commitSha = known?.headSha ?? sha(0x11);
    if (rest[2] === 'status')
      return this.#json(200, {
        state: 'pending',
        sha: commitSha,
        total_count: 1,
        statuses: [
          {
            context: 'ci/legacy',
            state: known?.number === 7 ? 'success' : 'pending',
            target_url: 'https://ci.example/1',
            description: 'Legacy CI',
          },
        ],
        repository: repoPayload(this.opts.web, 'acme', 'app'),
      });
    if (rest[2] === 'check-runs')
      return this.#json(200, {
        total_count: 2,
        check_runs: [
          {
            name: 'build',
            status: 'completed',
            conclusion: 'success',
            html_url: `${this.opts.web}/acme/app/runs/1`,
            output: { title: 'Build passed' },
          },
          {
            name: 'lint',
            status: 'completed',
            conclusion: 'neutral',
            html_url: `${this.opts.web}/acme/app/runs/2`,
            output: { title: null },
          },
        ],
      });
    return this.#error(404, 'Not Found');
  }

  #contents(req: SimRequest, rest: string[]): SimResponse {
    const path = rest.slice(1).map(decodeURIComponent).join('/');
    const file = (name: string, p: string): Record<string, unknown> => ({
      name,
      path: p,
      type: 'file',
      size: 10,
    });
    const dir = (name: string, p: string): Record<string, unknown> => ({
      name,
      path: p,
      type: 'dir',
      size: 0,
    });
    const files: Record<string, string> = {
      '.github/PULL_REQUEST_TEMPLATE.md': '## Summary\n\r\nWhat changed? ✨\n',
      'PULL_REQUEST_TEMPLATE/bugfix.md': '## Bug\n',
      'PULL_REQUEST_TEMPLATE/feature.md': '## Feature\n',
    };
    if (files[path] !== undefined)
      return {
        status: 200,
        headers: { 'content-type': 'application/vnd.github.raw+json' },
        body: files[path],
      };
    if (path === '.github')
      return this.#json(200, [
        dir('ISSUE_TEMPLATE', '.github/ISSUE_TEMPLATE'),
        file('PULL_REQUEST_TEMPLATE.md', '.github/PULL_REQUEST_TEMPLATE.md'),
      ]);
    if (path === '')
      return this.#json(200, [
        file('README.md', 'README.md'),
        dir('PULL_REQUEST_TEMPLATE', 'PULL_REQUEST_TEMPLATE'),
      ]);
    if (path === 'PULL_REQUEST_TEMPLATE')
      return this.#json(200, [
        file('bugfix.md', 'PULL_REQUEST_TEMPLATE/bugfix.md'),
        file('feature.md', 'PULL_REQUEST_TEMPLATE/feature.md'),
        file('notes.png', 'PULL_REQUEST_TEMPLATE/notes.png'),
      ]);
    return this.#error(404, 'Not Found');
  }

  #graphql(req: SimRequest, login: string | null): SimResponse {
    if (login === null) return this.#error(401, 'This endpoint requires you to be authenticated.');
    const vars = (JSON.parse(req.body ?? '{}') as { variables?: { num?: number } }).variables;
    const pr = this.prs.find((p) => p.number === vars?.num);
    if (pr === undefined)
      return this.#json(200, {
        data: { repository: { pullRequest: null } },
        errors: [{ type: 'NOT_FOUND', message: 'Could not resolve' }],
      });
    return this.#json(200, {
      data: {
        repository: {
          pullRequest: {
            reviewDecision:
              pr.number === 7 ? 'REVIEW_REQUIRED' : pr.number === 6 ? 'CHANGES_REQUESTED' : null,
            mergeable: pr.number === 6 ? 'CONFLICTING' : 'MERGEABLE',
          },
        },
      },
    });
  }
}

export const githubComSim = (): GithubSimulator =>
  new GithubSimulator({
    origin: 'https://api.github.com',
    web: 'https://github.com',
    apiPrefix: '',
    graphqlPath: '/graphql',
  });

export const ghesSim = (): GithubSimulator =>
  new GithubSimulator({
    origin: 'https://ghe.example.com/api/v3',
    web: 'https://ghe.example.com',
    apiPrefix: '/api/v3',
    graphqlPath: '/api/graphql',
  });
