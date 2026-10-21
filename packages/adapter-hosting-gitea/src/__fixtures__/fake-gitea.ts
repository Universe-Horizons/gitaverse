/**
 * An in-memory Gitea/Forgejo server (REST API v1 subset) answering `HttpRequest`s with
 * Gitea-shaped JSON, including `Link` / `X-Total-Count` pagination headers, error bodies and
 * status codes as the real server uses them. State changes persist, so write flows (create a pull
 * request, merge, update an issue) can be read back. Used behind `FakeHttpClient` (unit tests)
 * and behind undici's `MockAgent` (integration tests).
 *
 * The payload shapes follow Gitea 1.22 / Forgejo 8 (`models` of `/swagger.v1.json`): ISO dates,
 * `0001-01-01T00:00:00Z` for unset times, `null` lists.
 */
import type { HttpRequest } from '@git-averse/ports';

export interface FakeResponse {
  readonly status: number;
  readonly headers?: Record<string, string>;
  readonly body?: string;
}

type Json = Record<string, unknown>;

export interface FakeUser {
  readonly login: string;
  readonly token: string;
  readonly id: number;
}

export interface FakeStatus {
  readonly context: string;
  readonly status: string;
  readonly target_url?: string;
  readonly description?: string;
}

export interface FakePull {
  number: number;
  title: string;
  body: string;
  state: 'open' | 'closed';
  merged: boolean;
  merged_at: string | null;
  merge_commit_sha: string | null;
  user: string;
  head: { ref: string; sha: string; repo: string | null };
  base: { ref: string; sha: string };
  labels: number[];
  assignees: string[];
  reviewers: string[];
  mergeable: boolean;
  created_at: string;
  updated_at: string;
  diff: string;
  reviews: { id: number; state: string; user: string; dismissed: boolean }[];
}

export interface FakeIssue {
  number: number;
  title: string;
  body: string;
  state: 'open' | 'closed';
  user: string;
  labels: number[];
  assignees: string[];
  created_at: string;
  updated_at: string;
}

export interface FakeRepo {
  owner: string;
  name: string;
  private: boolean;
  description: string;
  defaultBranch: string;
  parent: string | null;
  branches: Map<string, string>;
  labels: { id: number; name: string }[];
  pulls: FakePull[];
  issues: FakeIssue[];
  statuses: Map<string, FakeStatus[]>;
  /** Repository files by path (`.gitea/PULL_REQUEST_TEMPLATE.md`). */
  files: Map<string, string>;
  updated_at: string;
}

const zeroTime = '0001-01-01T00:00:00Z';

function json(status: number, body: unknown, headers: Record<string, string> = {}): FakeResponse {
  return {
    status,
    headers: { 'content-type': 'application/json;charset=utf-8', ...headers },
    body: JSON.stringify(body),
  };
}

function problem(status: number, message: string, errors?: string[]): FakeResponse {
  return json(status, {
    message,
    url: 'https://example.invalid/api/swagger',
    ...(errors === undefined ? {} : { errors }),
  });
}

/** A deterministic 40-hex sha from a counter. */
export function fakeSha(n: number): string {
  return n.toString(16).padStart(40, '0');
}

export class FakeGitea {
  readonly users: FakeUser[] = [];
  readonly repos = new Map<string, FakeRepo>();
  /** Every request as `METHOD path` (without query), for assertions. */
  readonly log: string[] = [];
  /** The last request seen, for header and body assertions. */
  readonly requests: HttpRequest[] = [];
  /** When set, the next request is answered with 429 and this `Retry-After` (seconds). */
  rateLimitNext: number | undefined;
  /** When set, every request to a path matching it is answered with this status. */
  failPaths: { match: RegExp; status: number; message?: string; times: number }[] = [];
  /** Largest page the server serves (`MAX_RESPONSE_ITEMS`). */
  maxItems = 50;
  #seq = 1000;
  #labelSeq = 1;
  #reviewSeq = 1;
  #keySeq = 1;
  readonly keys: { id: number; title: string; key: string }[] = [];

  constructor(
    readonly host: string,
    readonly origin = `https://${host}`,
  ) {}

  addUser(login: string, token: string): FakeUser {
    const u = { login, token, id: this.users.length + 1 };
    this.users.push(u);
    return u;
  }

  addRepo(
    owner: string,
    name: string,
    opts: { private?: boolean; parent?: string; description?: string } = {},
  ): FakeRepo {
    const main = fakeSha(this.#seq++);
    const repo: FakeRepo = {
      owner,
      name,
      private: opts.private ?? false,
      description: opts.description ?? '',
      defaultBranch: 'main',
      parent: opts.parent ?? null,
      branches: new Map([['main', main]]),
      labels: [],
      pulls: [],
      issues: [],
      statuses: new Map(),
      files: new Map(),
      updated_at: '2024-03-01T10:00:00Z',
    };
    this.repos.set(`${owner}/${name}`.toLowerCase(), repo);
    return repo;
  }

  addBranch(repo: FakeRepo, name: string): string {
    const sha = fakeSha(this.#seq++);
    repo.branches.set(name, sha);
    return sha;
  }

  addLabel(repo: FakeRepo, name: string): number {
    const id = this.#labelSeq++;
    repo.labels.push({ id, name });
    return id;
  }

  addPull(
    repo: FakeRepo,
    p: Omit<Partial<FakePull>, 'head' | 'base'> & {
      head?: Partial<FakePull['head']>;
      base?: Partial<FakePull['base']>;
    } = {},
  ): FakePull {
    const number = p.number ?? this.#seq++;
    const headRef = p.head?.ref ?? `feature-${number}`;
    const sha = p.head?.sha ?? this.addBranch(repo, headRef);
    const pull: FakePull = {
      number,
      title: p.title ?? `Pull ${number}`,
      body: p.body ?? '',
      state: p.state ?? 'open',
      merged: p.merged ?? false,
      merged_at: p.merged_at ?? null,
      merge_commit_sha: p.merge_commit_sha ?? null,
      user: p.user ?? this.users[0]?.login ?? 'ghost',
      head: { ref: headRef, sha, repo: p.head?.repo ?? `${repo.owner}/${repo.name}` },
      base: {
        ref: p.base?.ref ?? repo.defaultBranch,
        sha: repo.branches.get('main') ?? fakeSha(1),
      },
      labels: p.labels ?? [],
      assignees: p.assignees ?? [],
      reviewers: p.reviewers ?? [],
      mergeable: p.mergeable ?? true,
      created_at: p.created_at ?? '2024-03-01T10:00:00Z',
      updated_at: p.updated_at ?? '2024-03-02T10:00:00Z',
      diff:
        p.diff ??
        `diff --git a/f${number}.txt b/f${number}.txt\nindex 0000000..1111111 100644\n--- a/f${number}.txt\n+++ b/f${number}.txt\n@@ -1 +1 @@\n-old\n+new\n`,
      reviews: p.reviews ?? [],
    };
    repo.pulls.push(pull);
    if (number >= this.#seq) this.#seq = number + 1;
    return pull;
  }

  addIssue(repo: FakeRepo, i: Partial<FakeIssue> = {}): FakeIssue {
    const number = i.number ?? this.#seq++;
    const issue: FakeIssue = {
      number,
      title: i.title ?? `Issue ${number}`,
      body: i.body ?? '',
      state: i.state ?? 'open',
      user: i.user ?? this.users[0]?.login ?? 'ghost',
      labels: i.labels ?? [],
      assignees: i.assignees ?? [],
      created_at: i.created_at ?? '2024-03-01T10:00:00Z',
      updated_at: i.updated_at ?? '2024-03-02T10:00:00Z',
    };
    repo.issues.push(issue);
    if (number >= this.#seq) this.#seq = number + 1;
    return issue;
  }

  // -------------------------------------------------------------------------------------------
  // Request handling
  // -------------------------------------------------------------------------------------------

  handle(req: HttpRequest): FakeResponse {
    this.requests.push(req);
    const url = new URL(req.url);
    this.log.push(`${req.method} ${url.pathname}`);
    if (url.origin !== new URL(this.origin).origin)
      return problem(404, `unknown origin ${url.origin}`);
    if (this.rateLimitNext !== undefined) {
      const s = this.rateLimitNext;
      this.rateLimitNext = undefined;
      return {
        status: 429,
        headers: { 'retry-after': String(s), 'content-type': 'application/json' },
        body: JSON.stringify({ message: 'rate limit exceeded' }),
      };
    }
    for (const f of this.failPaths) {
      if (f.times > 0 && f.match.test(`${req.method} ${url.pathname}`)) {
        f.times--;
        return problem(f.status, f.message ?? 'injected failure');
      }
    }
    const prefix = new URL(this.origin).pathname.replace(/\/$/, '');
    const apiRoot = `${prefix}/api/v1`;
    if (!url.pathname.startsWith(`${apiRoot}/`)) return problem(404, 'not an API path');
    const path = url.pathname.slice(apiRoot.length);
    const auth = this.#authenticate(req);
    if (auth === 'bad') return problem(401, 'user does not exist [uid: 0, name: ]');
    const body = this.#body(req);
    if (body === 'invalid') return problem(400, 'invalid body');
    const seg = path
      .split('/')
      .filter((s) => s !== '')
      .map(decodeURIComponent);
    try {
      return this.#route(req.method, seg, url, auth, body);
    } catch (e) {
      return problem(500, e instanceof Error ? e.message : 'fake server error');
    }
  }

  #authenticate(req: HttpRequest): FakeUser | undefined | 'bad' {
    const h = req.headers?.['authorization'];
    if (h === undefined) return undefined;
    const m = /^token (.+)$/.exec(String(h));
    const token = m?.[1];
    const user = this.users.find((u) => u.token === token);
    return user ?? 'bad';
  }

  #body(req: HttpRequest): Json | 'invalid' {
    if (req.body === undefined) return {};
    const text = typeof req.body === 'string' ? req.body : new TextDecoder().decode(req.body);
    try {
      const v: unknown = JSON.parse(text);
      return typeof v === 'object' && v !== null ? (v as Json) : 'invalid';
    } catch {
      return 'invalid';
    }
  }

  #canSee(repo: FakeRepo, user: FakeUser | undefined): boolean {
    return !repo.private || user?.login.toLowerCase() === repo.owner.toLowerCase();
  }

  #findRepo(owner: string, name: string, user: FakeUser | undefined): FakeRepo | undefined {
    const r = this.repos.get(`${owner}/${name}`.toLowerCase());
    return r !== undefined && this.#canSee(r, user) ? r : undefined;
  }

  #userJson(login: string): Json {
    const u = this.users.find((x) => x.login === login);
    return {
      id: u?.id ?? 99,
      login,
      username: login,
      full_name: `${login[0]?.toUpperCase() ?? ''}${login.slice(1)} Example`,
      avatar_url: `${this.origin}/avatars/${login}`,
    };
  }

  #repoJson(r: FakeRepo): Json {
    const slug = `${r.owner}/${r.name}`;
    const parent = r.parent === null ? undefined : this.repos.get(r.parent.toLowerCase());
    return {
      id: 1,
      owner: this.#userJson(r.owner),
      name: r.name,
      full_name: slug,
      description: r.description,
      private: r.private,
      fork: r.parent !== null,
      parent: parent === undefined ? null : this.#repoJson({ ...parent, parent: null }),
      empty: false,
      default_branch: r.defaultBranch,
      html_url: `${this.origin}/${slug}`,
      clone_url: `${this.origin}/${slug}.git`,
      ssh_url: `git@${this.host}:${slug}.git`,
      updated_at: r.updated_at,
    };
  }

  #sideJson(ref: string, sha: string, repoSlug: string | null): Json {
    const repo = repoSlug === null ? undefined : this.repos.get(repoSlug.toLowerCase());
    return {
      label: ref,
      ref,
      sha,
      repo_id: repo === undefined ? 0 : 1,
      repo: repo === undefined ? null : this.#repoJson(repo),
    };
  }

  #pullJson(r: FakeRepo, p: FakePull): Json {
    const labels = p.labels
      .map((id) => r.labels.find((l) => l.id === id))
      .filter((l) => l !== undefined);
    return {
      id: p.number + 10_000,
      number: p.number,
      user: this.#userJson(p.user),
      title: p.title,
      body: p.body,
      labels,
      state: p.state,
      is_locked: false,
      comments: 0,
      html_url: `${this.origin}/${r.owner}/${r.name}/pulls/${p.number}`,
      diff_url: `${this.origin}/${r.owner}/${r.name}/pulls/${p.number}.diff`,
      assignee: p.assignees[0] === undefined ? null : this.#userJson(p.assignees[0]),
      assignees: p.assignees.length === 0 ? null : p.assignees.map((a) => this.#userJson(a)),
      requested_reviewers:
        p.reviewers.length === 0 ? null : p.reviewers.map((a) => this.#userJson(a)),
      mergeable: p.mergeable,
      merged: p.merged,
      merged_at: p.merged_at,
      merge_commit_sha: p.merge_commit_sha,
      created_at: p.created_at,
      updated_at: p.updated_at,
      closed_at: p.state === 'closed' ? p.updated_at : null,
      due_date: null,
      base: this.#sideJson(p.base.ref, p.base.sha, `${r.owner}/${r.name}`),
      head: this.#sideJson(p.head.ref, p.head.sha, p.head.repo),
    };
  }

  #issueJson(r: FakeRepo, i: FakeIssue): Json {
    const labels = i.labels
      .map((id) => r.labels.find((l) => l.id === id))
      .filter((l) => l !== undefined);
    return {
      id: i.number + 20_000,
      number: i.number,
      user: this.#userJson(i.user),
      title: i.title,
      body: i.body,
      labels,
      state: i.state,
      assignees: i.assignees.length === 0 ? null : i.assignees.map((a) => this.#userJson(a)),
      html_url: `${this.origin}/${r.owner}/${r.name}/issues/${i.number}`,
      created_at: i.created_at,
      updated_at: i.updated_at,
      closed_at: i.state === 'closed' ? i.updated_at : null,
      pull_request: null,
      repository: { full_name: `${r.owner}/${r.name}` },
    };
  }

  #page(url: URL, items: Json[]): FakeResponse {
    const limit = Math.min(Number(url.searchParams.get('limit') ?? 30) || 30, this.maxItems);
    const page = Math.max(1, Number(url.searchParams.get('page') ?? 1) || 1);
    const slice = items.slice((page - 1) * limit, page * limit);
    const headers: Record<string, string> = { 'x-total-count': String(items.length) };
    if (page * limit < items.length) {
      const next = new URL(url.toString());
      next.searchParams.set('page', String(page + 1));
      next.searchParams.set('limit', String(limit));
      headers['link'] = `<${next.toString()}>; rel="next", <${next.toString()}>; rel="last"`;
    }
    return json(200, slice, headers);
  }

  #route(
    method: string,
    seg: string[],
    url: URL,
    user: FakeUser | undefined | 'bad',
    body: Json,
  ): FakeResponse {
    const me = user === 'bad' ? undefined : user;
    const [a, b, c, d, e, f] = seg;
    const need = (): FakeResponse | undefined =>
      me === undefined ? problem(401, 'token is required') : undefined;

    if (a === 'user' && b === undefined && method === 'GET')
      return need() ?? json(200, this.#userJson(me?.login ?? ''));

    if (a === 'user' && b === 'repos') {
      const denied = need();
      if (denied !== undefined) return denied;
      if (method === 'GET') {
        const mine = [...this.repos.values()].filter((r) => r.owner === me?.login);
        const orgs = [...this.repos.values()].filter((r) => r.owner !== me?.login && !r.private);
        return this.#page(
          url,
          [...mine, ...orgs].map((r) => this.#repoJson(r)),
        );
      }
      if (method === 'POST') return this.#createRepo(me?.login ?? '', body);
    }

    if (a === 'user' && b === 'keys' && method === 'POST') {
      const denied = need();
      if (denied !== undefined) return denied;
      const key = typeof body['key'] === 'string' ? body['key'] : '';
      const title = typeof body['title'] === 'string' ? body['title'] : '';
      if (title === '' || key === '') return problem(422, 'Validation Error');
      if (this.keys.some((k) => k.key === key))
        return problem(422, 'Key content has been used as non-deploy key');
      const k = { id: this.#keySeq++, title, key };
      this.keys.push(k);
      return json(201, { id: k.id, title, key, read_only: false });
    }

    if (a === 'orgs' && b !== undefined && c === 'repos') {
      if (
        !this.users.some((u) => u.login === b) &&
        ![...this.repos.values()].some((r) => r.owner === b)
      )
        return problem(404, 'GetOrgByName');
      if (this.#isUser(b)) return problem(404, 'GetOrgByName');
      if (method === 'GET')
        return this.#page(
          url,
          [...this.repos.values()]
            .filter((r) => r.owner === b && this.#canSee(r, me))
            .map((r) => this.#repoJson(r)),
        );
      if (method === 'POST') {
        const denied = need();
        return denied ?? this.#createRepo(b, body);
      }
    }
    if (a === 'orgs' && b !== undefined && c === 'labels') {
      if (this.#isUser(b)) return problem(404, 'GetOrgByName');
      return json(200, []);
    }
    if (a === 'users' && b !== undefined && c === 'repos' && method === 'GET') {
      if (!this.#isUser(b)) return problem(404, 'GetUserByName');
      return this.#page(
        url,
        [...this.repos.values()]
          .filter((r) => r.owner === b && this.#canSee(r, me))
          .map((r) => this.#repoJson(r)),
      );
    }

    if (a === 'repos' && b === 'search' && method === 'GET') {
      const q = (url.searchParams.get('q') ?? '').toLowerCase();
      const res = [...this.repos.values()].filter(
        (r) =>
          this.#canSee(r, me) &&
          (r.name.toLowerCase().includes(q) || r.description.toLowerCase().includes(q)),
      );
      const r = this.#page(
        url,
        res.map((x) => this.#repoJson(x)),
      );
      return {
        ...r,
        body: JSON.stringify({ ok: true, data: JSON.parse(r.body ?? '[]') as unknown }),
      };
    }

    if (a !== 'repos' || b === undefined || c === undefined) return problem(404, 'unknown route');
    const repo = this.#findRepo(b, c, me);
    if (repo === undefined) return problem(404, 'GetRepositoryByOwnerAndName');
    const rest = [e, f, seg[6]];

    if (d === undefined && method === 'GET') return json(200, this.#repoJson(repo));
    if (d === 'forks') return this.#forks(method, repo, url, me, body);
    if (d === 'labels' && method === 'GET')
      return this.#page(
        url,
        repo.labels.map((l) => ({ ...l })),
      );
    if (d === 'pulls') return this.#pulls(method, repo, rest, url, me, body);
    if (d === 'issues') return this.#issues(method, repo, rest, url, me, body);
    if (d === 'commits' && seg[seg.length - 1] === 'status' && method === 'GET') {
      const ref = seg.slice(4, -1).join('/');
      const sha = repo.branches.get(ref) ?? (/^[0-9a-f]{40}$/.test(ref) ? ref : undefined);
      if (sha === undefined) return problem(404, 'GetCommit');
      const statuses = repo.statuses.get(sha) ?? [];
      return json(200, {
        state: this.#combined(statuses),
        sha,
        total_count: statuses.length,
        statuses,
        commit_url: `${this.origin}/api/v1/repos/${repo.owner}/${repo.name}/commits/${sha}`,
      });
    }
    if (d === 'contents' && method === 'GET') {
      const dir = seg.slice(3 + 1).join('/');
      return this.#contents(repo, dir);
    }
    if (d === 'raw' && method === 'GET') {
      const file = seg.slice(4).join('/');
      const text = repo.files.get(file);
      return text === undefined
        ? problem(404, 'GetContentsOrList')
        : { status: 200, headers: { 'content-type': 'text/plain; charset=utf-8' }, body: text };
    }
    return problem(404, 'unknown route');
  }

  #isUser(login: string): boolean {
    return this.users.some((u) => u.login === login);
  }

  #combined(statuses: FakeStatus[]): string {
    if (statuses.length === 0) return '';
    for (const s of ['error', 'failure', 'warning', 'pending']) {
      if (statuses.some((x) => x.status === s)) return s;
    }
    return 'success';
  }

  #contents(repo: FakeRepo, dir: string): FakeResponse {
    const prefix = dir === '' ? '' : `${dir}/`;
    const entries = new Map<string, Json>();
    for (const path of repo.files.keys()) {
      if (!path.startsWith(prefix)) continue;
      const rel = path.slice(prefix.length);
      const slash = rel.indexOf('/');
      const name = slash < 0 ? rel : rel.slice(0, slash);
      entries.set(name, {
        name,
        path: `${prefix}${name}`,
        type: slash < 0 ? 'file' : 'dir',
      });
    }
    if (entries.size === 0 && dir !== '') return problem(404, 'GetContentsOrList');
    return json(200, [...entries.values()]);
  }

  #createRepo(owner: string, body: Json): FakeResponse {
    const name = typeof body['name'] === 'string' ? body['name'] : '';
    if (name === '') return problem(422, 'Validation Error', ['Name cannot be empty']);
    if (this.repos.has(`${owner}/${name}`.toLowerCase()))
      return problem(409, 'The repository with the same name already exists.');
    const repo = this.addRepo(owner, name, {
      private: body['private'] === true,
      description: typeof body['description'] === 'string' ? body['description'] : '',
    });
    return json(201, this.#repoJson(repo));
  }

  #forks(
    method: string,
    repo: FakeRepo,
    url: URL,
    me: FakeUser | undefined,
    body: Json,
  ): FakeResponse {
    if (method === 'GET') {
      const slug = `${repo.owner}/${repo.name}`.toLowerCase();
      return this.#page(
        url,
        [...this.repos.values()]
          .filter((r) => r.parent?.toLowerCase() === slug && this.#canSee(r, me))
          .map((r) => this.#repoJson(r)),
      );
    }
    if (me === undefined) return problem(401, 'token is required');
    const owner = typeof body['organization'] === 'string' ? body['organization'] : me.login;
    const name = typeof body['name'] === 'string' ? body['name'] : repo.name;
    if (this.repos.has(`${owner}/${name}`.toLowerCase()))
      return problem(409, 'The repository with the same name already exists.');
    const fork = this.addRepo(owner, name, { parent: `${repo.owner}/${repo.name}` });
    for (const [k, v] of repo.branches) fork.branches.set(k, v);
    return json(202, this.#repoJson(fork));
  }

  #pulls(
    method: string,
    repo: FakeRepo,
    rest: (string | undefined)[],
    url: URL,
    me: FakeUser | undefined,
    body: Json,
  ): FakeResponse {
    const [numPart, sub] = rest;
    if (numPart === undefined) {
      if (method === 'GET') {
        const state = url.searchParams.get('state') ?? 'open';
        const poster = url.searchParams.get('poster');
        const list = repo.pulls
          .filter((p) => state === 'all' || p.state === state)
          .filter((p) => poster === null || p.user.toLowerCase() === poster.toLowerCase())
          .sort((x, y) => y.number - x.number);
        return this.#page(
          url,
          list.map((p) => this.#pullJson(repo, p)),
        );
      }
      if (method === 'POST')
        return me === undefined
          ? problem(401, 'token is required')
          : this.#createPull(repo, me, body);
      return problem(405, 'method not allowed');
    }
    const isDiff = numPart.endsWith('.diff');
    const number = Number(isDiff ? numPart.slice(0, -5) : numPart);
    const pull = repo.pulls.find((p) => p.number === number);
    if (pull === undefined) return problem(404, 'GetPullRequestByIndex');
    if (isDiff)
      return {
        status: 200,
        headers: { 'content-type': 'text/plain; charset=utf-8' },
        body: pull.diff,
      };
    if (sub === undefined) {
      if (method === 'GET') return json(200, this.#pullJson(repo, pull));
      if (method === 'PATCH') {
        if (me === undefined) return problem(401, 'token is required');
        if (body['state'] === 'closed' || body['state'] === 'open') pull.state = body['state'];
        return json(201, this.#pullJson(repo, pull));
      }
    }
    if (sub === 'reviews') {
      if (method === 'GET')
        return json(
          200,
          pull.reviews.map((r) => ({
            id: r.id,
            state: r.state,
            dismissed: r.dismissed,
            user: this.#userJson(r.user),
            html_url: `${this.origin}/${repo.owner}/${repo.name}/pulls/${number}#review-${r.id}`,
          })),
        );
      if (method === 'POST') {
        if (me === undefined) return problem(401, 'token is required');
        if (pull.user === me.login && body['event'] === 'APPROVED')
          return problem(422, 'approve your own pull is not allowed');
        const text = typeof body['body'] === 'string' ? body['body'] : '';
        const comments = Array.isArray(body['comments']) ? body['comments'] : [];
        if (body['event'] === 'COMMENT' && text === '' && comments.length === 0)
          return problem(422, 'review content cannot be empty');
        const review = {
          id: this.#reviewSeq++,
          state: String(body['event']),
          user: me.login,
          dismissed: false,
        };
        pull.reviews.push(review);
        return json(200, {
          id: review.id,
          state: review.state,
          html_url: `${this.origin}/${repo.owner}/${repo.name}/pulls/${number}#review-${review.id}`,
          body: text,
        });
      }
    }
    if (sub === 'requested_reviewers' && method === 'POST') {
      if (me === undefined) return problem(401, 'token is required');
      const names = Array.isArray(body['reviewers']) ? (body['reviewers'] as unknown[]) : [];
      for (const n of names) {
        if (typeof n !== 'string' || !this.#isUser(n))
          return problem(404, `user does not exist [name: ${String(n)}]`);
        if (n === pull.user) return problem(422, 'the pull request author cannot review');
      }
      for (const n of names)
        if (!pull.reviewers.includes(String(n))) pull.reviewers.push(String(n));
      return json(201, []);
    }
    if (sub === 'merge' && method === 'POST') {
      if (me === undefined) return problem(401, 'token is required');
      return this.#merge(repo, pull, body);
    }
    return problem(404, 'unknown route');
  }

  #createPull(repo: FakeRepo, me: FakeUser, body: Json): FakeResponse {
    const title = typeof body['title'] === 'string' ? body['title'] : '';
    if (title.trim() === '') return problem(422, 'Validation Error', ['Title cannot be empty']);
    const headRaw = typeof body['head'] === 'string' ? body['head'] : '';
    const base = typeof body['base'] === 'string' ? body['base'] : '';
    let headRepo = `${repo.owner}/${repo.name}`;
    let headRef = headRaw;
    const colon = headRaw.indexOf(':');
    if (colon >= 0) {
      const owner = headRaw.slice(0, colon);
      headRef = headRaw.slice(colon + 1);
      const fork = [...this.repos.values()].find(
        (r) =>
          r.owner === owner &&
          r.parent?.toLowerCase() === `${repo.owner}/${repo.name}`.toLowerCase(),
      );
      if (fork === undefined) return problem(404, 'GetRepositoryByOwnerAndName');
      headRepo = `${fork.owner}/${fork.name}`;
      const sha = fork.branches.get(headRef);
      if (sha === undefined || !repo.branches.has(base)) return problem(404, 'GetBranch');
      return this.#finishPull(repo, me, body, title, headRef, headRepo, sha, base);
    }
    const sha = repo.branches.get(headRef);
    if (sha === undefined || !repo.branches.has(base)) return problem(404, 'GetBranch');
    if (headRef === base) return problem(422, 'head and base are the same');
    return this.#finishPull(repo, me, body, title, headRef, headRepo, sha, base);
  }

  #finishPull(
    repo: FakeRepo,
    me: FakeUser,
    body: Json,
    title: string,
    headRef: string,
    headRepo: string,
    sha: string,
    base: string,
  ): FakeResponse {
    if (
      repo.pulls.some(
        (p) =>
          p.state === 'open' &&
          p.head.ref === headRef &&
          p.head.repo === headRepo &&
          p.base.ref === base,
      )
    )
      return problem(409, 'pull request already exists for these targets');
    const assignees = Array.isArray(body['assignees']) ? (body['assignees'] as string[]) : [];
    const labels = Array.isArray(body['labels']) ? (body['labels'] as number[]) : [];
    const pull = this.addPull(repo, {
      title,
      body: typeof body['body'] === 'string' ? body['body'] : '',
      user: me.login,
      head: { ref: headRef, sha, repo: headRepo },
      base: { ref: base, sha: repo.branches.get(base) ?? '' },
      assignees,
      labels,
      created_at: '2024-04-01T10:00:00Z',
      updated_at: '2024-04-01T10:00:00Z',
    });
    return json(201, this.#pullJson(repo, pull));
  }

  #merge(repo: FakeRepo, pull: FakePull, body: Json): FakeResponse {
    if (pull.merged) return problem(405, 'The pull request has already been merged.');
    if (pull.state === 'closed') return problem(405, 'The pull request is closed.');
    if (/^\s*(WIP:|\[WIP\])/i.test(pull.title))
      return problem(405, 'This pull request is a work in progress');
    const expected = body['head_commit_id'];
    if (typeof expected === 'string' && expected !== '' && pull.head.sha !== expected)
      return problem(409, 'Head commit does not match the expected head commit id');
    if (!pull.mergeable) return problem(405, 'Pull request is not mergeable');
    const doIt = body['Do'];
    if (!['merge', 'rebase', 'squash', 'rebase-merge', 'fast-forward-only'].includes(String(doIt)))
      return problem(422, 'Validation Error', ['Do: invalid']);
    pull.merged = true;
    pull.state = 'closed';
    pull.merged_at = '2024-05-01T10:00:00Z';
    pull.merge_commit_sha = fakeSha(this.#seq++);
    if (body['delete_branch_after_merge'] === true) repo.branches.delete(pull.head.ref);
    return { status: 200, headers: {}, body: '' };
  }

  #issues(
    method: string,
    repo: FakeRepo,
    rest: (string | undefined)[],
    url: URL,
    me: FakeUser | undefined,
    body: Json,
  ): FakeResponse {
    const [numPart, sub] = rest;
    if (numPart === undefined) {
      if (method === 'GET') {
        const state = url.searchParams.get('state') ?? 'open';
        const q = (url.searchParams.get('q') ?? '').toLowerCase();
        const labels = (url.searchParams.get('labels') ?? '').split(',').filter((x) => x !== '');
        const createdBy = url.searchParams.get('created_by');
        const assignedBy = url.searchParams.get('assigned_by');
        const list = repo.issues
          .filter((i) => state === 'all' || i.state === state)
          .filter(
            (i) =>
              q === '' || i.title.toLowerCase().includes(q) || i.body.toLowerCase().includes(q),
          )
          .filter((i) =>
            labels.every((l) =>
              i.labels.some((id) => repo.labels.find((x) => x.id === id)?.name === l),
            ),
          )
          .filter((i) => createdBy === null || i.user === createdBy)
          .filter((i) => assignedBy === null || i.assignees.includes(assignedBy))
          .sort((x, y) => y.number - x.number);
        // Like the real server, `/issues` answers pull requests too unless `type=issues`.
        const pulls =
          url.searchParams.get('type') === 'issues'
            ? []
            : repo.pulls.map((p) => ({
                ...this.#pullJson(repo, p),
                pull_request: { merged: p.merged },
              }));
        return this.#page(url, [...list.map((i) => this.#issueJson(repo, i)), ...pulls]);
      }
      if (method === 'POST') {
        if (me === undefined) return problem(401, 'token is required');
        const title = typeof body['title'] === 'string' ? body['title'] : '';
        if (title.trim() === '') return problem(422, 'Validation Error', ['Title cannot be empty']);
        const assignees = Array.isArray(body['assignees']) ? (body['assignees'] as string[]) : [];
        const bad = assignees.find((a) => !this.#isUser(a));
        if (bad !== undefined) return problem(422, `user does not exist [name: ${bad}]`);
        const issue = this.addIssue(repo, {
          title,
          body: typeof body['body'] === 'string' ? body['body'] : '',
          user: me.login,
          labels: Array.isArray(body['labels']) ? (body['labels'] as number[]) : [],
          assignees,
          created_at: '2024-04-01T10:00:00Z',
          updated_at: '2024-04-01T10:00:00Z',
        });
        return json(201, this.#issueJson(repo, issue));
      }
    }
    if (numPart === undefined) return problem(405, 'method not allowed');
    const number = Number(numPart);
    const asPull = repo.pulls.find((p) => p.number === number);
    if (asPull !== undefined && method === 'GET')
      return json(200, {
        ...this.#pullJson(repo, asPull),
        pull_request: { merged: asPull.merged },
      });
    const issue = repo.issues.find((i) => i.number === number);
    if (issue === undefined) return problem(404, 'GetIssueByID');
    if (sub === undefined && method === 'GET') return json(200, this.#issueJson(repo, issue));
    if (me === undefined) return problem(401, 'token is required');
    if (sub === undefined && method === 'PATCH') {
      if (typeof body['title'] === 'string') issue.title = body['title'];
      if (typeof body['body'] === 'string') issue.body = body['body'];
      if (body['state'] === 'open' || body['state'] === 'closed') issue.state = body['state'];
      if (Array.isArray(body['assignees'])) issue.assignees = body['assignees'] as string[];
      issue.updated_at = '2024-04-02T10:00:00Z';
      return json(201, this.#issueJson(repo, issue));
    }
    if (sub === 'labels' && method === 'PUT') {
      const ids = Array.isArray(body['labels']) ? (body['labels'] as number[]) : [];
      if (ids.some((id) => !repo.labels.some((l) => l.id === id)))
        return problem(422, 'label does not exist');
      issue.labels = ids;
      return json(
        200,
        ids.map((id) => repo.labels.find((l) => l.id === id)),
      );
    }
    return problem(404, 'unknown route');
  }
}

export { zeroTime };
