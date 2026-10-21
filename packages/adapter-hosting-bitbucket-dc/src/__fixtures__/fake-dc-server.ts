/**
 * A stateful in-memory Bitbucket Data Center (REST 1.0 subset) served through undici's
 * `MockAgent`, mounted under a context path (`/bitbucket`). Models projects, repositories,
 * pull requests (version counter, merge strategies, vetoes), build statuses, SSH keys, raw files,
 * personal access tokens, rate limiting and failure injection.
 */
import { MockAgent } from 'undici';

export interface FakeUser {
  name: string;
  slug: string;
  displayName: string;
}

export interface FakePr {
  id: number;
  version: number;
  title: string;
  description: string;
  state: 'OPEN' | 'MERGED' | 'DECLINED';
  draft: boolean;
  from: { repo: string; branch: string; sha: string };
  to: { repo: string; branch: string; sha: string };
  author: string;
  reviewers: { name: string; status: 'UNAPPROVED' | 'APPROVED' | 'NEEDS_WORK' }[];
  created: number;
  updated: number;
  closed?: number;
  mergeCommit?: string;
  conflicted?: boolean;
  vetoes?: string[];
}

export interface FakeRepo {
  key: string;
  slug: string;
  description: string;
  public: boolean;
  origin?: string;
  defaultBranch: string | null;
  files: Record<string, string>;
}

export interface FakeCall {
  method: string;
  path: string;
  query: URLSearchParams;
  auth: string | undefined;
  body: unknown;
}

interface Out {
  statusCode: number;
  data: string;
  responseOptions: { headers: Record<string, string> };
}

const json = (status: number, body: unknown, headers: Record<string, string> = {}): Out => ({
  statusCode: status,
  data: JSON.stringify(body),
  responseOptions: { headers: { 'content-type': 'application/json;charset=UTF-8', ...headers } },
});
const text = (status: number, body: string, headers: Record<string, string> = {}): Out => ({
  statusCode: status,
  data: body,
  responseOptions: { headers: { 'content-type': 'text/plain', ...headers } },
});
const problem = (
  status: number,
  message: string,
  exceptionName?: string,
  extra: object = {},
): Out => json(status, { errors: [{ context: null, message, exceptionName, ...extra }] });

export const sha = (c: string): string => c.repeat(40);

export class FakeDcServer {
  readonly origin: string;
  readonly context: string;
  readonly users = new Map<string, FakeUser>();
  readonly tokens = new Map<string, string>();
  readonly repos = new Map<string, FakeRepo>();
  readonly pulls: FakePr[] = [];
  readonly comments: { pr: number; id: number; body: Record<string, unknown> }[] = [];
  readonly deletedComments: number[] = [];
  readonly builds = new Map<
    string,
    { state: string; key: string; name: string; url: string; description?: string }[]
  >();
  readonly sshKeys: { id: number; text: string; label: string }[] = [];
  readonly deletedBranches: string[] = [];
  readonly calls: FakeCall[] = [];
  readonly agent = new MockAgent();
  readonly #failures: { match: RegExp; out: () => Out; remaining: number }[] = [];
  #nextId = 100;
  #now = 1_700_000_000_000;
  /** Extra PR fields a test wants to see (e.g. `draft` support). */
  supportsDraft = true;

  constructor(origin = 'https://bitbucket.example.test', context = '/bitbucket') {
    this.origin = origin;
    this.context = context;
    this.agent.disableNetConnect();
    this.agent
      .get(origin)
      .intercept({ path: () => true, method: () => true })
      .reply((opts) => {
        const out = this.#handle(opts.method, opts.path, opts.headers, opts.body);
        return out;
      })
      .persist();
  }

  get root(): string {
    return `${this.origin}${this.context}`;
  }

  addUser(name: string, token: string, displayName = name): void {
    this.users.set(name.toLowerCase(), { name, slug: name.toLowerCase(), displayName });
    this.tokens.set(token, name);
  }

  addRepo(key: string, slug: string, init: Partial<FakeRepo> = {}): FakeRepo {
    const repo: FakeRepo = {
      key,
      slug,
      description: '',
      public: false,
      defaultBranch: 'main',
      files: {},
      ...init,
    };
    this.repos.set(`${key.toLowerCase()}/${slug.toLowerCase()}`, repo);
    return repo;
  }

  addPr(key: string, slug: string, init: Partial<FakePr> & { id: number }): FakePr {
    const repo = `${key}/${slug}`;
    const pr: FakePr = {
      version: 0,
      title: `PR ${init.id}`,
      description: '',
      state: 'OPEN',
      draft: false,
      from: { repo, branch: 'feature', sha: sha('b') },
      to: { repo, branch: 'main', sha: sha('a') },
      author: [...this.users.values()][0]?.name ?? 'ann',
      reviewers: [],
      created: this.#now,
      updated: this.#now,
      ...init,
    };
    this.pulls.push(pr);
    return pr;
  }

  /** The next `count` requests whose path matches get `status` (default 429 with a hint). */
  failNext(match: RegExp, out: () => Out, count = 1): void {
    this.#failures.push({ match, out, remaining: count });
  }

  rateLimit(retryAfterSeconds: number, count = 1, match = /.*/): void {
    this.failNext(match, () => problem(429, 'Too many requests', undefined, {}), count);
    const last = this.#failures[this.#failures.length - 1];
    if (last !== undefined) {
      last.out = () => ({
        ...problem(429, 'Too many requests'),
        responseOptions: {
          headers: { 'retry-after': String(retryAfterSeconds), 'content-type': 'application/json' },
        },
      });
    }
  }

  asOut = { json, text, problem };

  #user(headers: unknown): string | undefined {
    const raw = this.#header(headers, 'authorization');
    if (raw === undefined) return undefined;
    const m = /^Bearer (.+)$/.exec(raw);
    return m === null ? undefined : this.tokens.get(m[1] ?? '');
  }

  #header(headers: unknown, name: string): string | undefined {
    if (headers === undefined || headers === null) return undefined;
    const rec = headers as Record<string, string | string[]>;
    for (const [k, v] of Object.entries(rec)) {
      if (k.toLowerCase() === name) return Array.isArray(v) ? v.join(', ') : v;
    }
    return undefined;
  }

  #page(values: unknown[], q: URLSearchParams): Out {
    const limit = Number(q.get('limit') ?? 25);
    const start = Number(q.get('start') ?? 0);
    const slice = values.slice(start, start + limit);
    const last = start + limit >= values.length;
    return json(200, {
      size: slice.length,
      limit,
      isLastPage: last,
      start,
      values: slice,
      ...(last ? {} : { nextPageStart: start + limit }),
    });
  }

  repoJson(r: FakeRepo): unknown {
    const base = this.root;
    const origin = r.origin === undefined ? undefined : this.repos.get(r.origin.toLowerCase());
    return {
      slug: r.slug,
      id: 1,
      name: r.slug,
      description: r.description || undefined,
      scmId: 'git',
      state: 'AVAILABLE',
      forkable: true,
      public: r.public,
      project: {
        key: r.key,
        id: 1,
        name: r.key,
        public: false,
        type: r.key.startsWith('~') ? 'PERSONAL' : 'NORMAL',
      },
      ...(origin === undefined ? {} : { origin: this.repoJson(origin) }),
      links: {
        clone: [
          {
            href: `${base}/scm/${r.key.toLowerCase()}/${r.slug}.git`.replace(
              'https://',
              'https://ann@',
            ),
            name: 'http',
          },
          {
            href: `ssh://git@${new URL(this.origin).hostname}:7999/${r.key.toLowerCase()}/${r.slug}.git`,
            name: 'ssh',
          },
        ],
        self: [{ href: `${base}/projects/${r.key}/repos/${r.slug}/browse` }],
      },
    };
  }

  userJson(u: FakeUser): unknown {
    return {
      name: u.name,
      emailAddress: `${u.name}@example.test`,
      id: 7,
      displayName: u.displayName,
      active: true,
      slug: u.slug,
      type: 'NORMAL',
      links: { self: [{ href: `${this.root}/users/${u.slug}` }] },
    };
  }

  prJson(p: FakePr): unknown {
    const side = (s: FakePr['from']): unknown => {
      const [k = '', sl = ''] = s.repo.split('/');
      const r = this.repos.get(`${k.toLowerCase()}/${sl.toLowerCase()}`);
      return {
        id: `refs/heads/${s.branch}`,
        displayId: s.branch,
        latestCommit: s.sha,
        ...(r === undefined ? {} : { repository: this.repoJson(r) }),
      };
    };
    const user = (n: string): unknown =>
      this.userJson(this.users.get(n.toLowerCase()) ?? { name: n, slug: n, displayName: n });
    const [k = '', sl = ''] = p.to.repo.split('/');
    return {
      id: p.id,
      version: p.version,
      title: p.title,
      description: p.description || undefined,
      state: p.state,
      open: p.state === 'OPEN',
      closed: p.state !== 'OPEN',
      ...(this.supportsDraft ? { draft: p.draft } : {}),
      createdDate: p.created,
      updatedDate: p.updated,
      ...(p.closed === undefined ? {} : { closedDate: p.closed }),
      fromRef: side(p.from),
      toRef: side(p.to),
      author: { user: user(p.author), role: 'AUTHOR', approved: false, status: 'UNAPPROVED' },
      reviewers: p.reviewers.map((r) => ({
        user: user(r.name),
        role: 'REVIEWER',
        approved: r.status === 'APPROVED',
        status: r.status,
      })),
      properties: {
        ...(p.conflicted === undefined
          ? {}
          : { mergeResult: { outcome: p.conflicted ? 'CONFLICTED' : 'CLEAN' } }),
        ...(p.mergeCommit === undefined
          ? {}
          : { mergeCommit: { id: p.mergeCommit, displayId: p.mergeCommit.slice(0, 11) } }),
      },
      links: { self: [{ href: `${this.root}/projects/${k}/repos/${sl}/pull-requests/${p.id}` }] },
    };
  }

  #handle(method: string, rawPath: string, headers: unknown, rawBody: unknown): Out {
    const url = new URL(rawPath, this.origin);
    let path = decodeURIComponent(url.pathname);
    const q = url.searchParams;
    const auth = this.#header(headers, 'authorization');
    let body: unknown;
    if (typeof rawBody === 'string' && rawBody !== '') body = JSON.parse(rawBody);
    this.calls.push({ method, path, query: q, auth, body });
    for (const f of this.#failures) {
      if (f.remaining > 0 && f.match.test(path)) {
        f.remaining--;
        return f.out();
      }
    }
    if (!path.startsWith(this.context)) return problem(404, 'no such context');
    path = path.slice(this.context.length);
    const me = this.#user(headers);
    if (auth !== undefined && me === undefined) return problem(401, 'Authentication failed');

    if (path === '/plugins/servlet/applinks/whoami') {
      return me === undefined
        ? text(200, '')
        : text(200, me, { 'x-ausername': encodeURIComponent(me) });
    }
    let m: RegExpExecArray | null;
    if ((m = /^\/rest\/api\/1\.0\/users\/([^/]+)$/.exec(path)) !== null) {
      const u = this.users.get((m[1] ?? '').toLowerCase());
      return u === undefined
        ? problem(404, 'no user', 'com.atlassian.bitbucket.user.NoSuchUserException')
        : json(200, this.userJson(u));
    }
    if (path === '/rest/api/1.0/repos' && method === 'GET') {
      const name = q.get('name')?.toLowerCase();
      const all = [...this.repos.values()].filter(
        (r) => name === undefined || r.slug.toLowerCase().includes(name),
      );
      return this.#page(
        all.map((r) => this.repoJson(r)),
        q,
      );
    }
    if ((m = /^\/rest\/api\/1\.0\/projects\/([^/]+)\/repos$/.exec(path)) !== null) {
      const key = (m[1] ?? '').toLowerCase();
      if (method === 'GET') {
        return this.#page(
          [...this.repos.values()]
            .filter((r) => r.key.toLowerCase() === key)
            .map((r) => this.repoJson(r)),
          q,
        );
      }
      if (method === 'POST') {
        if (me === undefined) return problem(401, 'Authentication required');
        const b = body as { name?: string };
        const name = b.name ?? '';
        if (this.repos.has(`${key}/${name.toLowerCase()}`)) {
          return problem(
            409,
            'This repository URL is already taken.',
            'com.atlassian.bitbucket.repository.RepositoryNameExistsException',
          );
        }
        const repo = this.addRepo(m[1] ?? '', name.toLowerCase(), {
          description: (body as { description?: string }).description ?? '',
          public: (body as { public?: boolean }).public === true,
          defaultBranch: null,
        });
        return json(201, this.repoJson(repo));
      }
    }
    if ((m = /^\/rest\/api\/1\.0\/projects\/([^/]+)\/repos\/([^/]+)(\/.*)?$/.exec(path)) !== null) {
      return this.#repoRoutes(method, m[1] ?? '', m[2] ?? '', m[3] ?? '', q, body, me);
    }
    if ((m = /^\/rest\/build-status\/1\.0\/commits\/([^/]+)$/.exec(path)) !== null) {
      return this.#page(this.builds.get((m[1] ?? '').toLowerCase()) ?? [], q);
    }
    if (path === '/rest/ssh/1.0/keys' && method === 'POST') {
      if (me === undefined) return problem(401, 'Authentication required');
      const b = body as { text: string; label: string };
      if (this.sshKeys.some((k) => k.text === b.text)) {
        return problem(
          409,
          'Key already exists',
          'com.atlassian.bitbucket.ssh.DuplicateKeyException',
        );
      }
      const key = { id: this.#nextId++, text: b.text, label: b.label };
      this.sshKeys.push(key);
      return json(201, key);
    }
    if (
      (m = /^\/rest\/branch-utils\/1\.0\/projects\/([^/]+)\/repos\/([^/]+)\/branches$/.exec(
        path,
      )) !== null &&
      method === 'DELETE'
    ) {
      this.deletedBranches.push((body as { name: string }).name);
      return { statusCode: 204, data: '', responseOptions: { headers: {} } };
    }
    return problem(404, `Unknown endpoint ${method} ${path}`);
  }

  #repoRoutes(
    method: string,
    key: string,
    slug: string,
    rest: string,
    q: URLSearchParams,
    body: unknown,
    me: string | undefined,
  ): Out {
    const repo = this.repos.get(`${key.toLowerCase()}/${slug.toLowerCase()}`);
    const gone = (): Out =>
      problem(
        404,
        `Repository ${key}/${slug} does not exist.`,
        'com.atlassian.bitbucket.repository.NoSuchRepositoryException',
      );
    if (rest === '' && method === 'GET')
      return repo === undefined ? gone() : json(200, this.repoJson(repo));
    if (repo === undefined) return gone();
    if (rest === '' && method === 'POST') {
      if (me === undefined) return problem(401, 'Authentication required');
      const b = body as { name?: string; project: { key: string } };
      const name = (b.name ?? repo.slug).toLowerCase();
      if (this.repos.has(`${b.project.key.toLowerCase()}/${name}`)) {
        return problem(
          409,
          'exists',
          'com.atlassian.bitbucket.repository.RepositoryNameExistsException',
        );
      }
      const fork = this.addRepo(b.project.key, name, {
        origin: `${repo.key}/${repo.slug}`,
        defaultBranch: repo.defaultBranch,
      });
      return json(201, this.repoJson(fork));
    }
    if (rest === '/branches/default') {
      return repo.defaultBranch === null
        ? problem(
            404,
            'no default branch',
            'com.atlassian.bitbucket.repository.NoDefaultBranchException',
          )
        : json(200, {
            id: `refs/heads/${repo.defaultBranch}`,
            displayId: repo.defaultBranch,
            isDefault: true,
          });
    }
    if (rest === '/forks') {
      return this.#page(
        [...this.repos.values()]
          .filter((r) => r.origin?.toLowerCase() === `${key}/${slug}`.toLowerCase())
          .map((r) => this.repoJson(r)),
        q,
      );
    }
    if (rest === '/commits') {
      const until = q.get('until') ?? '';
      if (until === 'nope')
        return problem(
          404,
          'no such commit',
          'com.atlassian.bitbucket.commit.NoSuchCommitException',
        );
      const pr = this.pulls.find((p) => p.from.branch === until);
      const id = /^[0-9a-f]{40}$/.test(until) ? until : (pr?.from.sha ?? sha('a'));
      return json(200, {
        size: 1,
        limit: 1,
        isLastPage: true,
        start: 0,
        values: [{ id, displayId: id.slice(0, 11) }],
      });
    }
    let m: RegExpExecArray | null;
    if ((m = /^\/raw\/(.+)$/.exec(rest)) !== null) {
      const content = repo.files[m[1] ?? ''];
      return content === undefined
        ? problem(404, 'no such file', 'com.atlassian.bitbucket.content.NoSuchPathException')
        : text(200, content);
    }
    if (rest === '/pull-requests' && method === 'GET') {
      const state = q.get('state') ?? 'OPEN';
      const at = q.get('at');
      const filter = q.get('filterText')?.toLowerCase();
      const authorFilters = this.#roleFilters(q);
      const list = this.pulls
        .filter((p) => p.to.repo.toLowerCase() === `${key}/${slug}`.toLowerCase())
        .filter((p) => state === 'ALL' || p.state === state)
        .filter((p) => at === null || `refs/heads/${p.to.branch}` === at)
        .filter((p) => filter === undefined || p.title.toLowerCase().includes(filter))
        .filter((p) =>
          authorFilters.every(([role, user]) =>
            role === 'AUTHOR' ? p.author === user : p.reviewers.some((r) => r.name === user),
          ),
        )
        .sort((a, b) => b.id - a.id);
      return this.#page(
        list.map((p) => this.prJson(p)),
        q,
      );
    }
    if (rest === '/pull-requests' && method === 'POST') {
      if (me === undefined) return problem(401, 'Authentication required');
      const b = body as {
        title: string;
        description?: string;
        draft?: boolean;
        fromRef: { id: string; repository: { slug: string; project: { key: string } } };
        toRef: { id: string };
        reviewers: { user: { name: string } }[];
      };
      const from = b.fromRef.id.replace('refs/heads/', '');
      const to = b.toRef.id.replace('refs/heads/', '');
      for (const r of b.reviewers) {
        if (!this.users.has(r.user.name.toLowerCase()))
          return problem(
            400,
            `User ${r.user.name} does not exist`,
            'com.atlassian.bitbucket.user.NoSuchUserException',
          );
      }
      if (
        this.pulls.some((p) => p.state === 'OPEN' && p.from.branch === from && p.to.branch === to)
      ) {
        return problem(
          409,
          'Only one pull request may be open for a given source and target branch',
          'com.atlassian.bitbucket.pull.DuplicatePullRequestException',
        );
      }
      const pr = this.addPr(key, slug, {
        id: Math.max(0, ...this.pulls.map((p) => p.id)) + 1,
        title: b.title,
        description: b.description ?? '',
        draft: b.draft === true,
        author: me,
        from: {
          repo: `${b.fromRef.repository.project.key}/${b.fromRef.repository.slug}`,
          branch: from,
          sha: sha('d'),
        },
        to: { repo: `${key}/${slug}`, branch: to, sha: sha('a') },
        reviewers: b.reviewers.map((r) => ({ name: r.user.name, status: 'UNAPPROVED' as const })),
      });
      return json(201, this.prJson(pr));
    }
    if (
      (m =
        /^\/pull-requests\/(\d+)(\.diff|\/merge|\/comments(?:\/(\d+))?|\/participants\/([^/]+))?$/.exec(
          rest,
        )) !== null
    ) {
      const pr = this.pulls.find(
        (p) =>
          p.id === Number(m?.[1]) && p.to.repo.toLowerCase() === `${key}/${slug}`.toLowerCase(),
      );
      if (pr === undefined)
        return problem(
          404,
          `Pull request ${m[1]} does not exist.`,
          'com.atlassian.bitbucket.pull.NoSuchPullRequestException',
        );
      const sub = m[2] ?? '';
      if (sub === '' && method === 'GET') return json(200, this.prJson(pr));
      if (sub === '.diff') {
        return text(
          200,
          `diff --git a/f.txt b/f.txt\r\nindex 1..2 100644\r\n--- a/f.txt\r\n+++ b/f.txt\r\n@@ -1 +1 @@\r\n-é\r\n+日本\r\n`,
        );
      }
      if (sub === '/merge' && method === 'GET') {
        return json(200, {
          canMerge: pr.vetoes === undefined,
          conflicted: pr.conflicted === true,
          outcome: pr.conflicted === true ? 'CONFLICTED' : 'CLEAN',
          vetoes: [],
        });
      }
      if (sub === '/merge' && method === 'POST') {
        if (me === undefined) return problem(401, 'Authentication required');
        if (pr.state !== 'OPEN')
          return problem(409, 'not open', 'com.atlassian.bitbucket.pull.PullRequestStateException');
        if (Number(q.get('version')) !== pr.version)
          return problem(
            409,
            'out of date',
            'com.atlassian.bitbucket.pull.PullRequestOutOfDateException',
          );
        if (pr.vetoes !== undefined) {
          return problem(
            409,
            'Merge vetoed',
            'com.atlassian.bitbucket.pull.PullRequestMergeVetoedException',
            {
              vetoes: pr.vetoes.map((v) => ({ summaryMessage: v, detailedMessage: v })),
            },
          );
        }
        pr.state = 'MERGED';
        pr.closed = pr.updated = this.#now + 1000;
        pr.version++;
        pr.mergeCommit = sha('e');
        this.mergeBodies.push({
          strategy: (body as { strategyId: string }).strategyId,
          message: (body as { message?: string }).message,
        });
        return json(200, this.prJson(pr));
      }
      if (sub === '/comments' && method === 'POST') {
        const id = this.#nextId++;
        this.comments.push({ pr: pr.id, id, body: body as Record<string, unknown> });
        return json(201, { id, version: 0, text: (body as { text: string }).text });
      }
      if (sub.startsWith('/comments/') && method === 'DELETE') {
        const id = Number(m[3]);
        const i = this.comments.findIndex((c) => c.pr === pr.id && c.id === id);
        if (i < 0)
          return problem(
            404,
            'No such comment',
            'com.atlassian.bitbucket.comment.NoSuchCommentException',
          );
        if (q.get('version') !== '0')
          return problem(409, 'stale', 'com.atlassian.bitbucket.comment.CommentOutOfDateException');
        this.comments.splice(i, 1);
        this.deletedComments.push(id);
        return text(204, '');
      }
      if (sub.startsWith('/participants/') && method === 'PUT') {
        const name = m[4] ?? '';
        const status = (body as { status: 'APPROVED' | 'NEEDS_WORK' }).status;
        const existing = pr.reviewers.find((r) => r.name.toLowerCase() === name.toLowerCase());
        if (existing === undefined) pr.reviewers.push({ name, status });
        else existing.status = status;
        return json(200, {
          user: { name },
          role: 'REVIEWER',
          approved: status === 'APPROVED',
          status,
        });
      }
    }
    return problem(404, `Unknown endpoint ${method} ${rest}`);
  }

  readonly mergeBodies: { strategy: string; message: string | undefined }[] = [];

  #roleFilters(q: URLSearchParams): [string, string][] {
    const out: [string, string][] = [];
    for (let i = 1; i < 5; i++) {
      const role = q.get(`role.${i}`);
      const user = q.get(`username.${i}`);
      if (role !== null && user !== null) out.push([role, user]);
    }
    return out;
  }
}
