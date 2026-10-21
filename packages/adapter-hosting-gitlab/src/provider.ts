/** `HostingProviderPort` over the GitLab REST API v4 (GitLab.com and self-managed). */
import {
  err,
  ok,
  type AppError,
  type AsyncResult,
  type CallOptions,
  type Result,
} from '@git-averse/kernel';

import type { ApiResponse, GitlabClient, Scope } from './client.js';
import { gitlabError, type RawResponse } from './errors.js';
import {
  asArray,
  asObject,
  forkSourceId,
  mapCiStatus,
  mapIssue,
  mapList,
  mapMergeRequest,
  mapRepo,
  mapTemplate,
  mapUser,
  mapped,
  PayloadError,
  renderChange,
  type Json,
  type ResolvedSource,
} from './mappers.js';
import type {
  HostedCiStatus,
  HostedForkSpec,
  HostedIssue,
  HostedIssuePatch,
  HostedIssueQuery,
  HostedIssueSpec,
  HostedMergeResult,
  HostedMergeSpec,
  HostedPage,
  HostedPageQuery,
  HostedPrQuery,
  HostedPrSpec,
  HostedPrTemplate,
  HostedPullRequest,
  HostedRepo,
  HostedRepoId,
  HostedRepoQuery,
  HostedRepoSpec,
  HostedReview,
  HostedReviewSpec,
  HostedSshKey,
  HostedUser,
  HostingProviderPort,
  ProviderContext,
} from './provider-types.js';
import { checkRepoId, nextCursor, pageParams, projectPath } from './urls.js';

const MAX_TEMPLATES = 20;
const MAX_STATUS_PAGES = 5;
const MAX_FORK_LOOKUPS = 20;
const MAX_USER_LOOKUPS = 50;
const SOURCE_TTL_MS = 5 * 60_000;
const SOURCE_CACHE_MAX = 200;
const REBASE_POLLS = 20;
const REBASE_POLL_MS = 1000;

type Query = Readonly<Record<string, string | number | boolean | undefined>>;

const draftPrefix = /^\s*(?:\[draft\]|\(draft\)|draft:|\[wip\]|wip:)\s*/i;
const sshKeyPattern =
  /^(?:ssh-[a-z0-9-]+|ecdsa-sha2-nistp\d+|sk-[a-z0-9@.-]+) [A-Za-z0-9+/]+={0,3}(?: [^\r\n]*)?$/;

/** Port states to GitLab's (`Map`s: a caller's `toString` must not hit the prototype). */
const prStates: ReadonlyMap<string, string> = new Map([
  ['open', 'opened'],
  ['closed', 'closed'],
  ['merged', 'merged'],
  ['all', 'all'],
]);
const issueStates: ReadonlyMap<string, string> = new Map([
  ['open', 'opened'],
  ['closed', 'closed'],
  ['all', 'all'],
]);

const invalid = (key: string, fallback: string): Result<never> =>
  err(gitlabError('InvalidArgument', key, fallback));

function pageOf<T>(items: T[], headers: Readonly<Record<string, string>>): HostedPage<T> {
  return { items, nextCursor: nextCursor(headers) };
}

function positive(n: number, what: string): Result<number> {
  return Number.isSafeInteger(n) && n > 0
    ? ok(n)
    : invalid('badNumber', `${what} must be a positive integer.`);
}

function sameRepoId(a: HostedRepoId, b: HostedRepoId): boolean {
  return (
    a.owner.toLowerCase() === b.owner.toLowerCase() && a.name.toLowerCase() === b.name.toLowerCase()
  );
}

function commaLabels(labels: readonly string[]): Result<string> {
  if (labels.some((l) => l.includes(',') || l.trim() === '')) {
    return invalid('badLabel', 'Labels must not be empty or contain commas.');
  }
  return ok(labels.join(','));
}

function fence(text: string): string {
  const longest = Math.max(0, ...[...text.matchAll(/`+/g)].map((m) => m[0].length));
  return '`'.repeat(Math.max(3, longest + 1));
}

/** A connection to one GitLab instance. */
export class GitlabProvider implements HostingProviderPort {
  readonly id = 'gitlab';
  readonly #client: GitlabClient;
  readonly #host: string;
  readonly #sources = new Map<number, { at: number; value: ResolvedSource }>();

  constructor(ctx: ProviderContext, client: GitlabClient) {
    this.#client = client;
    this.#host = ctx.host.toLowerCase();
  }

  matches(host: string): boolean {
    const norm = (h: string): string => h.toLowerCase().replace(/:443$/, '');
    return norm(host) === norm(this.#host);
  }

  // -------------------------------------------------------------------------------------------
  // Users and repositories
  // -------------------------------------------------------------------------------------------

  currentUser(o?: CallOptions): AsyncResult<HostedUser> {
    return this.#client.run(o, async (s) => {
      const r = await this.#client.call({ method: 'GET', path: 'user', requireAuth: true }, s);
      if (!r.ok) return r;
      return mapped('user', () => mapUser(r.value.json));
    });
  }

  repos(query: HostedRepoQuery, o?: CallOptions): AsyncResult<HostedPage<HostedRepo>> {
    return this.#client.run(o, async (s) => {
      const page = pageParams(query);
      if (!page.ok) return page;
      let path = 'projects';
      const q: Record<string, string | number | boolean | undefined> = {
        ...page.value,
        order_by: 'last_activity_at',
        sort: 'desc',
        search: query.search,
        simple: false,
      };
      if (query.owner !== undefined) {
        const owner = checkRepoId({ host: this.#host, owner: query.owner, name: 'x' });
        if (!owner.ok) return owner;
        const enc = encodeURIComponent(query.owner);
        const group = await this.#client.call(
          {
            method: 'GET',
            path: `groups/${enc}/projects`,
            query: { ...q, include_subgroups: true },
          },
          s,
        );
        if (group.ok) return this.#repoPage(group.value);
        if (group.error.code !== 'NotFound') return group;
        path = `users/${enc}/projects`;
      } else if (query.affiliation === 'member') {
        q['membership'] = true;
      } else {
        q['owned'] = true;
      }
      const r = await this.#client.call({ method: 'GET', path, query: q }, s);
      return r.ok ? this.#repoPage(r.value) : r;
    });
  }

  repo(id: HostedRepoId, o?: CallOptions): AsyncResult<HostedRepo> {
    return this.#client.run(o, async (s) => {
      const p = projectPath(id);
      if (!p.ok) return p;
      const r = await this.#client.call({ method: 'GET', path: p.value }, s);
      if (!r.ok) return r;
      return mapped('project', () => mapRepo(r.value.json, this.#host));
    });
  }

  readonly forks = {
    list: (
      repo: HostedRepoId,
      page?: HostedPageQuery,
      o?: CallOptions,
    ): AsyncResult<HostedPage<HostedRepo>> =>
      this.#client.run(o, async (s) => {
        const p = projectPath(repo);
        if (!p.ok) return p;
        const pp = pageParams(page);
        if (!pp.ok) return pp;
        const r = await this.#client.call(
          {
            method: 'GET',
            path: `${p.value}/forks`,
            query: { ...pp.value, order_by: 'last_activity_at' },
          },
          s,
        );
        return r.ok ? this.#repoPage(r.value) : r;
      }),
    create: (repo: HostedRepoId, spec: HostedForkSpec, o?: CallOptions): AsyncResult<HostedRepo> =>
      this.#client.run(o, async (s) => {
        const p = projectPath(repo);
        if (!p.ok) return p;
        const body: Record<string, string> = {};
        if (spec.owner !== undefined) body['namespace_path'] = spec.owner;
        if (spec.name !== undefined) {
          if (spec.name.trim() === '')
            return invalid('badName', 'The fork name must not be empty.');
          body['name'] = spec.name;
          body['path'] = spec.name;
        }
        const r = await this.#client.call({ method: 'POST', path: `${p.value}/fork`, body }, s);
        if (!r.ok) return r;
        return mapped('project', () => mapRepo(r.value.json, this.#host));
      }),
  };

  createRepo(spec: HostedRepoSpec, o?: CallOptions): AsyncResult<HostedRepo> {
    return this.#client.run(o, async (s) => {
      if (spec.name.trim() === '')
        return invalid('badName', 'The repository name must not be empty.');
      const body: Record<string, unknown> = {
        name: spec.name,
        path: spec.name,
        visibility: spec.private ? 'private' : 'public',
        initialize_with_readme: spec.initialize === true,
      };
      if (spec.description !== undefined) body['description'] = spec.description;
      if (spec.owner !== undefined) {
        const ns = await this.#client.call(
          { method: 'GET', path: `namespaces/${encodeURIComponent(spec.owner)}` },
          s,
        );
        if (!ns.ok) return ns;
        const id = asObject(ns.value.json)?.['id'];
        if (typeof id !== 'number') {
          return err(gitlabError('ParseError', 'badPayload', 'Unexpected GitLab namespace.'));
        }
        body['namespace_id'] = id;
      }
      const r = await this.#client.call({ method: 'POST', path: 'projects', body }, s);
      if (!r.ok) return r;
      return mapped('project', () => mapRepo(r.value.json, this.#host));
    });
  }

  // -------------------------------------------------------------------------------------------
  // Merge requests
  // -------------------------------------------------------------------------------------------

  readonly pullRequests = {
    list: (
      repo: HostedRepoId,
      query: HostedPrQuery,
      o?: CallOptions,
    ): AsyncResult<HostedPage<HostedPullRequest>> =>
      this.#client.run(o, async (s) => {
        const p = projectPath(repo);
        if (!p.ok) return p;
        const pp = pageParams(query);
        if (!pp.ok) return pp;
        const state = prStates.get(query.state ?? 'open');
        if (state === undefined) return invalid('badState', 'Unknown merge request state.');
        const r = await this.#client.call(
          {
            method: 'GET',
            path: `${p.value}/merge_requests`,
            query: {
              ...pp.value,
              state,
              order_by: 'updated_at',
              sort: 'desc',
              author_username: query.author,
              assignee_username: query.assignee,
              reviewer_username: query.reviewer,
              source_branch:
                query.head?.includes(':') === true
                  ? query.head.slice(query.head.indexOf(':') + 1)
                  : query.head,
              target_branch: query.base,
              search: query.search,
            },
          },
          s,
        );
        if (!r.ok) return r;
        const list = asArray(r.value.json);
        if (list === undefined) {
          return err(
            gitlabError(
              'ParseError',
              'badPayload',
              'Unexpected GitLab merge requests: not a list.',
            ),
          );
        }
        const sources = await this.#resolveSources(list, s);
        if (!sources.ok) return sources;
        const items = mapList(list, 'merge requests', (e) => this.#mapMr(e, repo, sources.value));
        return items.ok ? ok(pageOf(items.value, r.value.headers)) : items;
      }),

    get: (repo: HostedRepoId, number: number, o?: CallOptions): AsyncResult<HostedPullRequest> =>
      this.#client.run(o, async (s) => {
        const mr = await this.#fetchMr(repo, number, s);
        if (!mr.ok) return mr;
        const approvals = await this.#approvals(repo, number, s);
        if (!approvals.ok) return approvals;
        return this.#mapOne(mr.value, repo, s, approvals.value);
      }),

    create: (
      repo: HostedRepoId,
      spec: HostedPrSpec,
      o?: CallOptions,
    ): AsyncResult<HostedPullRequest> => this.#client.run(o, (s) => this.#createMr(repo, spec, s)),

    merge: (
      repo: HostedRepoId,
      number: number,
      spec: HostedMergeSpec,
      o?: CallOptions,
    ): AsyncResult<HostedMergeResult> =>
      this.#client.run(o, (s) => this.#merge(repo, number, spec, s)),

    review: (
      repo: HostedRepoId,
      number: number,
      spec: HostedReviewSpec,
      o?: CallOptions,
    ): AsyncResult<HostedReview> => this.#client.run(o, (s) => this.#review(repo, number, spec, s)),

    diff: (repo: HostedRepoId, number: number, o?: CallOptions): AsyncResult<string> =>
      this.#client.run(o, (s) => this.#diff(repo, number, s)),
  };

  // -------------------------------------------------------------------------------------------
  // Issues
  // -------------------------------------------------------------------------------------------

  readonly issues = {
    list: (
      repo: HostedRepoId,
      query: HostedIssueQuery,
      o?: CallOptions,
    ): AsyncResult<HostedPage<HostedIssue>> =>
      this.#client.run(o, async (s) => {
        const p = projectPath(repo);
        if (!p.ok) return p;
        const pp = pageParams(query);
        if (!pp.ok) return pp;
        let labels: string | undefined;
        if (query.labels !== undefined && query.labels.length > 0) {
          const l = commaLabels(query.labels);
          if (!l.ok) return l;
          labels = l.value;
        }
        const state = issueStates.get(query.state ?? 'open');
        if (state === undefined) return invalid('badState', 'Unknown issue state.');
        const r = await this.#client.call(
          {
            method: 'GET',
            path: `${p.value}/issues`,
            query: {
              ...pp.value,
              state,
              order_by: 'updated_at',
              sort: 'desc',
              assignee_username: query.assignee,
              author_username: query.author,
              labels,
              search: query.search,
            },
          },
          s,
        );
        if (!r.ok) return r;
        const items = mapList(r.value.json, 'issues', mapIssue);
        return items.ok ? ok(pageOf(items.value, r.value.headers)) : items;
      }),

    get: (repo: HostedRepoId, number: number, o?: CallOptions): AsyncResult<HostedIssue> =>
      this.#client.run(o, async (s) => {
        const p = projectPath(repo);
        if (!p.ok) return p;
        const n = positive(number, 'The issue number');
        if (!n.ok) return n;
        const r = await this.#client.call(
          { method: 'GET', path: `${p.value}/issues/${n.value}` },
          s,
        );
        if (!r.ok) return r;
        return mapped('issue', () => mapIssue(r.value.json));
      }),

    create: (
      repo: HostedRepoId,
      spec: HostedIssueSpec,
      o?: CallOptions,
    ): AsyncResult<HostedIssue> =>
      this.#client.run(o, async (s) => {
        const p = projectPath(repo);
        if (!p.ok) return p;
        if (spec.title.trim() === '')
          return invalid('badTitle', 'The issue title must not be empty.');
        const labels = commaLabels(spec.labels);
        if (!labels.ok) return labels;
        const ids = await this.#userIds(spec.assignees, s);
        if (!ids.ok) return ids;
        const body: Record<string, unknown> = { title: spec.title, description: spec.body };
        if (spec.labels.length > 0) body['labels'] = labels.value;
        if (ids.value.length > 0) body['assignee_ids'] = ids.value;
        const r = await this.#client.call({ method: 'POST', path: `${p.value}/issues`, body }, s);
        if (!r.ok) return r;
        return mapped('issue', () => mapIssue(r.value.json));
      }),

    update: (
      repo: HostedRepoId,
      number: number,
      patch: HostedIssuePatch,
      o?: CallOptions,
    ): AsyncResult<HostedIssue> =>
      this.#client.run(o, async (s) => {
        const p = projectPath(repo);
        if (!p.ok) return p;
        const n = positive(number, 'The issue number');
        if (!n.ok) return n;
        const body: Record<string, unknown> = {};
        if (patch.title !== undefined) {
          if (patch.title.trim() === '')
            return invalid('badTitle', 'The issue title must not be empty.');
          body['title'] = patch.title;
        }
        if (patch.body !== undefined) body['description'] = patch.body;
        if (patch.state !== undefined)
          body['state_event'] = patch.state === 'closed' ? 'close' : 'reopen';
        if (patch.labels !== undefined) {
          const labels = commaLabels(patch.labels);
          if (!labels.ok) return labels;
          body['labels'] = labels.value;
        }
        if (patch.assignees !== undefined) {
          const ids = await this.#userIds(patch.assignees, s);
          if (!ids.ok) return ids;
          body['assignee_ids'] = ids.value;
        }
        const r = await this.#client.call(
          { method: 'PUT', path: `${p.value}/issues/${n.value}`, body },
          s,
        );
        if (!r.ok) return r;
        return mapped('issue', () => mapIssue(r.value.json));
      }),
  };

  // -------------------------------------------------------------------------------------------
  // CI, templates, SSH keys
  // -------------------------------------------------------------------------------------------

  ciStatus(repo: HostedRepoId, ref: string, o?: CallOptions): AsyncResult<HostedCiStatus> {
    return this.#client.run(o, async (s) => {
      const p = projectPath(repo);
      if (!p.ok) return p;
      if (ref.trim() === '') return invalid('badRef', 'The ref must not be empty.');
      const commit = await this.#client.call(
        { method: 'GET', path: `${p.value}/repository/commits/${encodeURIComponent(ref)}` },
        s,
      );
      if (!commit.ok) return commit;
      const sha = asObject(commit.value.json)?.['id'];
      if (typeof sha !== 'string') {
        return err(gitlabError('ParseError', 'badPayload', 'Unexpected GitLab commit.'));
      }
      const statuses: unknown[] = [];
      let cursor: string | undefined;
      for (let i = 0; i < MAX_STATUS_PAGES; i++) {
        const pp = pageParams({ ...(cursor === undefined ? {} : { cursor }), perPage: 100 });
        if (!pp.ok) return pp;
        const r = await this.#client.call(
          {
            method: 'GET',
            path: `${p.value}/repository/commits/${encodeURIComponent(sha)}/statuses`,
            query: pp.value,
          },
          s,
        );
        if (!r.ok) return r;
        statuses.push(...(asArray(r.value.json) ?? []));
        cursor = nextCursor(r.value.headers) ?? undefined;
        if (cursor === undefined) break;
      }
      const pipelines = await this.#client.call(
        {
          method: 'GET',
          path: `${p.value}/pipelines`,
          query: { sha, per_page: 1, order_by: 'id', sort: 'desc' },
        },
        s,
      );
      if (!pipelines.ok && !['NotFound', 'AuthFailed'].includes(pipelines.error.code))
        return pipelines;
      const pipeline = pipelines.ok
        ? asObject((asArray(pipelines.value.json) ?? [])[0])
        : undefined;
      return mapped('commit status', () => mapCiStatus(sha, statuses, pipeline));
    });
  }

  templates(repo: HostedRepoId, o?: CallOptions): AsyncResult<readonly HostedPrTemplate[]> {
    return this.#client.run(o, async (s) => {
      const p = projectPath(repo);
      if (!p.ok) return p;
      const list = await this.#client.call(
        { method: 'GET', path: `${p.value}/templates/merge_requests`, query: { per_page: 100 } },
        s,
      );
      if (!list.ok) return list;
      const keys = (asArray(list.value.json) ?? [])
        .map((t) => asObject(t)?.['key'])
        .filter((k): k is string => typeof k === 'string' && k !== '')
        .slice(0, MAX_TEMPLATES);
      const out: HostedPrTemplate[] = [];
      for (const key of keys) {
        const r = await this.#client.call(
          { method: 'GET', path: `${p.value}/templates/merge_requests/${encodeURIComponent(key)}` },
          s,
        );
        if (!r.ok) {
          if (r.error.code === 'NotFound') continue;
          return r;
        }
        const t = mapped('template', () => mapTemplate(key, r.value.json));
        if (!t.ok) return t;
        out.push(t.value);
      }
      return ok(out);
    });
  }

  uploadSshKey(title: string, publicKey: string, o?: CallOptions): AsyncResult<HostedSshKey> {
    return this.#client.run(o, async (s) => {
      const t = title.trim();
      // eslint-disable-next-line no-control-regex -- control characters are refused on purpose
      if (t === '' || t.length > 255 || /[\u0000-\u001f\u007f]/.test(t)) {
        return invalid('badTitle', 'The key title must be 1 to 255 printable characters.');
      }
      const key = publicKey.trim();
      if (!sshKeyPattern.test(key)) {
        return invalid(
          'badKey',
          'The public key must be a single OpenSSH line (type base64 [comment]).',
        );
      }
      const r = await this.#client.call(
        { method: 'POST', path: 'user/keys', body: { title: t, key } },
        s,
      );
      if (!r.ok) return r;
      return mapped('ssh key', () => {
        const o2 = asObject(r.value.json);
        const id = o2?.['id'];
        if (typeof id !== 'number' && typeof id !== 'string') throw new PayloadError('no key id');
        return { id: String(id), title: typeof o2?.['title'] === 'string' ? o2['title'] : t };
      });
    });
  }

  // -------------------------------------------------------------------------------------------
  // Internals
  // -------------------------------------------------------------------------------------------

  #repoPage(res: ApiResponse): Result<HostedPage<HostedRepo>> {
    const items = mapList(res.json, 'projects', (e) => mapRepo(e, this.#host));
    return items.ok ? ok(pageOf(items.value, res.headers)) : items;
  }

  #webCloneUrl(repo: HostedRepoId): string {
    const bases = this.#client.bases;
    const web = bases.ok ? bases.value.web : `https://${this.#host}`;
    return `${web}/${repo.owner}/${repo.name}.git`;
  }

  async #fetchMr(
    repo: HostedRepoId,
    number: number,
    s: Scope,
    query?: Query,
  ): Promise<Result<Json>> {
    const p = projectPath(repo);
    if (!p.ok) return p;
    const n = positive(number, 'The merge request number');
    if (!n.ok) return n;
    const r = await this.#client.call(
      {
        method: 'GET',
        path: `${p.value}/merge_requests/${n.value}`,
        ...(query === undefined ? {} : { query }),
      },
      s,
    );
    if (!r.ok) return r;
    const o = asObject(r.value.json);
    return o === undefined
      ? err(gitlabError('ParseError', 'badPayload', 'Unexpected GitLab merge request.'))
      : ok(o);
  }

  /** Approvals are best effort: a failure other than a cancellation only loses `approved`. */
  async #approvals(
    repo: HostedRepoId,
    number: number,
    s: Scope,
  ): Promise<Result<Json | undefined>> {
    const p = projectPath(repo);
    if (!p.ok) return p;
    const r = await this.#client.call(
      { method: 'GET', path: `${p.value}/merge_requests/${number}/approvals` },
      s,
    );
    if (r.ok) return ok(asObject(r.value.json));
    if (r.error.code === 'Cancelled' || r.error.code === 'Timeout') return r;
    return ok(undefined);
  }

  async #mapOne(
    mr: Json,
    repo: HostedRepoId,
    s: Scope,
    approvals?: Json,
  ): Promise<Result<HostedPullRequest>> {
    const sources = await this.#resolveSources([mr], s);
    if (!sources.ok) return sources;
    return mapped('merge request', () => this.#mapMr(mr, repo, sources.value, approvals));
  }

  #mapMr(
    x: unknown,
    base: HostedRepoId,
    sources: ReadonlyMap<number, ResolvedSource>,
    approvals?: Json,
  ): HostedPullRequest {
    const sourceId = forkSourceId(x);
    const source = sourceId === undefined ? undefined : sources.get(sourceId);
    return mapMergeRequest(x, {
      base,
      baseCloneUrl: this.#webCloneUrl(base),
      ...(source === undefined ? {} : { source }),
      ...(approvals === undefined ? {} : { approvals }),
    });
  }

  /** Resolves the repositories of fork head sides (one lookup per distinct project, cached). */
  async #resolveSources(
    mrs: readonly unknown[],
    s: Scope,
  ): Promise<Result<ReadonlyMap<number, ResolvedSource>>> {
    const out = new Map<number, ResolvedSource>();
    const now = this.#client.clock.now();
    let lookups = 0;
    for (const mr of mrs) {
      const id = forkSourceId(mr);
      if (id === undefined || out.has(id)) continue;
      const cached = this.#sources.get(id);
      if (cached !== undefined && now - cached.at < SOURCE_TTL_MS) {
        out.set(id, cached.value);
        continue;
      }
      if (lookups >= MAX_FORK_LOOKUPS) {
        out.set(id, { repo: null, cloneUrl: null });
        continue;
      }
      lookups++;
      const r = await this.#client.call({ method: 'GET', path: `projects/${id}` }, s);
      let value: ResolvedSource;
      if (r.ok) {
        const repo = mapped('project', () => mapRepo(r.value.json, this.#host));
        value = repo.ok
          ? { repo: repo.value.id, cloneUrl: repo.value.httpsCloneUrl }
          : { repo: null, cloneUrl: null };
      } else if (r.error.code === 'NotFound' || r.error.code === 'AuthFailed') {
        value = { repo: null, cloneUrl: null };
      } else {
        return r;
      }
      if (this.#sources.size >= SOURCE_CACHE_MAX) this.#sources.clear();
      this.#sources.set(id, { at: now, value });
      out.set(id, value);
    }
    return ok(out);
  }

  /** Usernames to ids, in order; an unknown user is `InvalidArgument`. */
  async #userIds(names: readonly string[], s: Scope): Promise<Result<number[]>> {
    if (names.length > MAX_USER_LOOKUPS) return invalid('tooManyUsers', 'Too many users.');
    const ids: number[] = [];
    for (const name of names) {
      if (name.trim() === '') return invalid('badUser', 'A user name must not be empty.');
      const r = await this.#client.call(
        { method: 'GET', path: 'users', query: { username: name } },
        s,
      );
      if (!r.ok) return r;
      const hit = (asArray(r.value.json) ?? [])
        .map(asObject)
        .find(
          (u) =>
            typeof u?.['username'] === 'string' &&
            u['username'].toLowerCase() === name.toLowerCase(),
        );
      const id = hit?.['id'];
      if (typeof id !== 'number') {
        return err(
          gitlabError('InvalidArgument', 'unknownUser', `GitLab has no user "${name}".`, {
            user: name,
          }),
        );
      }
      ids.push(id);
    }
    return ok(ids);
  }

  async #createMr(
    repo: HostedRepoId,
    spec: HostedPrSpec,
    s: Scope,
  ): Promise<Result<HostedPullRequest>> {
    const base = projectPath(repo);
    if (!base.ok) return base;
    if (spec.title.trim() === '')
      return invalid('badTitle', 'The merge request title must not be empty.');
    if (spec.head.branch.trim() === '' || spec.base.trim() === '') {
      return invalid('badBranch', 'Head and base branch names must not be empty.');
    }
    const labels = commaLabels(spec.labels);
    if (!labels.ok) return labels;
    const assignees = await this.#userIds(spec.assignees, s);
    if (!assignees.ok) return assignees;
    const reviewers = await this.#userIds(spec.reviewers, s);
    if (!reviewers.ok) return reviewers;
    const body: Record<string, unknown> = {
      source_branch: spec.head.branch,
      target_branch: spec.base,
      title: spec.draft && !draftPrefix.test(spec.title) ? `Draft: ${spec.title}` : spec.title,
      description: spec.body,
    };
    if (spec.labels.length > 0) body['labels'] = labels.value;
    if (assignees.value.length > 0) body['assignee_ids'] = assignees.value;
    if (reviewers.value.length > 0) body['reviewer_ids'] = reviewers.value;
    let target = base.value;
    const fork = spec.head.repo;
    if (fork !== undefined && !sameRepoId(fork, repo)) {
      const src = projectPath(fork);
      if (!src.ok) return src;
      const project = await this.#client.call({ method: 'GET', path: base.value }, s);
      if (!project.ok) return project;
      const targetId = asObject(project.value.json)?.['id'];
      if (typeof targetId !== 'number') {
        return err(gitlabError('ParseError', 'badPayload', 'Unexpected GitLab project.'));
      }
      body['target_project_id'] = targetId;
      target = src.value;
    }
    const r = await this.#client.call(
      {
        method: 'POST',
        path: `${target}/merge_requests`,
        body,
        mapError: (res) => this.#createError(res),
      },
      s,
    );
    if (!r.ok) return r;
    const mr = asObject(r.value.json);
    if (mr === undefined)
      return err(gitlabError('ParseError', 'badPayload', 'Unexpected GitLab merge request.'));
    return this.#mapOne(mr, repo, s);
  }

  #createError(res: RawResponse): AppError | undefined {
    if (res.status !== 409) return undefined;
    return gitlabError(
      'PreconditionFailed',
      'alreadyExists',
      'An open merge request already exists for this branch pair.',
      { status: 409, reason: 'alreadyExists' },
    );
  }

  async #merge(
    repo: HostedRepoId,
    number: number,
    spec: HostedMergeSpec,
    s: Scope,
  ): Promise<Result<HostedMergeResult>> {
    const p = projectPath(repo);
    if (!p.ok) return p;
    const n = positive(number, 'The merge request number');
    if (!n.ok) return n;
    let expected = spec.expectedHeadSha?.toLowerCase();
    if (expected !== undefined && !/^[0-9a-f]{7,64}$/.test(expected)) {
      return invalid('badSha', 'expectedHeadSha is not a commit id.');
    }
    const base = `${p.value}/merge_requests/${n.value}`;
    if (spec.method === 'rebase') {
      const rebased = await this.#rebase(base, expected, s);
      if (!rebased.ok) return rebased;
      expected = rebased.value;
    } else if (expected !== undefined && expected.length !== 40 && expected.length !== 64) {
      // GitLab compares `sha` exactly: resolve an abbreviated id to the full head first.
      const full = await this.#checkHead(base, expected, s);
      if (!full.ok) return full;
      expected = full.value;
    }
    const message = [spec.title, spec.message]
      .filter((x): x is string => x !== undefined && x !== '')
      .join('\n\n');
    const body: Record<string, unknown> = {};
    if (expected !== undefined) body['sha'] = expected;
    if (spec.method === 'squash') {
      body['squash'] = true;
      if (message !== '') body['squash_commit_message'] = message;
    } else if (message !== '') {
      body['merge_commit_message'] = message;
    }
    if (spec.deleteBranch !== undefined) body['should_remove_source_branch'] = spec.deleteBranch;
    const r = await this.#client.call(
      {
        method: 'PUT',
        path: `${base}/merge`,
        body,
        mapError: (res) =>
          res.status === 409
            ? gitlabError(
                'PreconditionFailed',
                'headChanged',
                'The merge request head changed since it was reviewed.',
                {
                  status: 409,
                  reason: 'headChanged',
                },
              )
            : undefined,
      },
      s,
    );
    if (!r.ok) return r;
    const o = asObject(r.value.json) ?? {};
    const sha = o['merge_commit_sha'] ?? o['squash_commit_sha'];
    return ok({
      merged: o['state'] === 'merged',
      sha: typeof sha === 'string' && sha !== '' ? sha : null,
    });
  }

  /** The current head sha (lower case); `headChanged` when it does not start with `expected`. */
  async #checkHead(base: string, expected: string | undefined, s: Scope): Promise<Result<string>> {
    const before = await this.#client.call({ method: 'GET', path: base }, s);
    if (!before.ok) return before;
    const head = asObject(before.value.json)?.['sha'];
    if (
      typeof head !== 'string' ||
      (expected !== undefined && !head.toLowerCase().startsWith(expected))
    ) {
      return err(
        gitlabError(
          'PreconditionFailed',
          'headChanged',
          'The merge request head changed since it was reviewed.',
          {
            reason: 'headChanged',
          },
        ),
      );
    }
    return ok(head.toLowerCase());
  }

  /** Rebases the source branch and waits for it; returns the new head sha. */
  async #rebase(base: string, expected: string | undefined, s: Scope): Promise<Result<string>> {
    if (expected !== undefined) {
      const checked = await this.#checkHead(base, expected, s);
      if (!checked.ok) return checked;
    }
    const start = await this.#client.call({ method: 'PUT', path: `${base}/rebase`, body: {} }, s);
    if (!start.ok) return start;
    for (let i = 0; i < REBASE_POLLS; i++) {
      const poll = await this.#client.call(
        { method: 'GET', path: base, query: { include_rebase_in_progress: true } },
        s,
      );
      if (!poll.ok) return poll;
      const o = asObject(poll.value.json) ?? {};
      if (o['rebase_in_progress'] !== true) {
        const failure = o['merge_error'];
        if (typeof failure === 'string' && failure !== '') {
          return err(
            gitlabError(
              'PreconditionFailed',
              'rebaseFailed',
              `GitLab could not rebase: ${failure}`,
              {
                reason: 'notMergeable',
              },
            ),
          );
        }
        const sha = o['sha'];
        if (typeof sha !== 'string') {
          return err(gitlabError('ParseError', 'badPayload', 'Unexpected GitLab merge request.'));
        }
        return ok(sha.toLowerCase());
      }
      if (!(await this.#client.sleep(REBASE_POLL_MS, s))) {
        return err(gitlabError('Cancelled', 'cancelled', 'The operation was cancelled.'));
      }
    }
    return err(
      gitlabError(
        'PreconditionFailed',
        'rebaseInProgress',
        'GitLab is still rebasing the merge request.',
        {
          reason: 'rebaseInProgress',
        },
        true,
      ),
    );
  }

  async #review(
    repo: HostedRepoId,
    number: number,
    spec: HostedReviewSpec,
    s: Scope,
  ): Promise<Result<HostedReview>> {
    const p = projectPath(repo);
    if (!p.ok) return p;
    const n = positive(number, 'The merge request number');
    if (!n.ok) return n;
    if (spec.event === 'requestChanges') {
      return err(
        gitlabError(
          'Unsupported',
          'unsupported',
          'GitLab has no REST endpoint to request changes.',
          {
            feature: 'review.requestChanges',
          },
        ),
      );
    }
    const text = spec.body.trim();
    if (spec.event === 'comment' && text === '' && spec.comments.length === 0) {
      return invalid('emptyReview', 'A comment review needs a body or line comments.');
    }
    for (const c of spec.comments) {
      if (c.path === '' || !Number.isSafeInteger(c.line) || c.line < 1) {
        return invalid('badComment', 'A line comment needs a path and a line number of 1 or more.');
      }
      if (c.suggestion !== undefined && c.side === 'left') {
        return invalid('badComment', 'A suggestion can only change the new (right) side.');
      }
    }
    const mr = await this.#fetchMr(repo, n.value, s);
    if (!mr.ok) return mr;
    const webUrl = typeof mr.value['web_url'] === 'string' ? mr.value['web_url'] : null;
    const base = `${p.value}/merge_requests/${n.value}`;
    let lastNote: string | undefined;
    let posted = 0;
    const refs = asObject(mr.value['diff_refs']);
    if (
      spec.comments.length > 0 &&
      (typeof refs?.['head_sha'] !== 'string' || typeof refs['base_sha'] !== 'string')
    ) {
      return err(
        gitlabError('PreconditionFailed', 'noDiffRefs', 'The merge request has no diff yet.', {
          reason: 'noDiff',
        }),
      );
    }
    for (const c of spec.comments) {
      let body = c.body;
      if (c.suggestion !== undefined) {
        const f = fence(c.suggestion);
        body = `${body}\n\n${f}suggestion:-0+0\n${c.suggestion}\n${f}`;
      }
      const position: Record<string, unknown> = {
        position_type: 'text',
        base_sha: refs?.['base_sha'],
        start_sha: refs?.['start_sha'] ?? refs?.['base_sha'],
        head_sha: refs?.['head_sha'],
        old_path: c.path,
        new_path: c.path,
        [c.side === 'left' ? 'old_line' : 'new_line']: c.line,
      };
      const r = await this.#client.call(
        { method: 'POST', path: `${base}/discussions`, body: { body, position } },
        s,
      );
      if (!r.ok)
        return err({ ...r.error, details: { ...r.error.details, postedComments: posted } });
      posted++;
      lastNote = noteId(r.value.json) ?? lastNote;
    }
    if (text !== '') {
      const r = await this.#client.call(
        { method: 'POST', path: `${base}/notes`, body: { body: spec.body } },
        s,
      );
      if (!r.ok)
        return err({ ...r.error, details: { ...r.error.details, postedComments: posted } });
      lastNote = noteId(r.value.json) ?? lastNote;
    }
    if (spec.event === 'approve') {
      const r = await this.#client.call({ method: 'POST', path: `${base}/approve`, body: {} }, s);
      if (!r.ok) {
        return err({
          ...r.error,
          details: { ...r.error.details, postedComments: posted, postedSummary: text !== '' },
        });
      }
    }
    return ok({
      id: lastNote ?? `approve:${n.value}`,
      state: spec.event,
      webUrl:
        webUrl === null ? null : lastNote === undefined ? webUrl : `${webUrl}#note_${lastNote}`,
    });
  }

  async #diff(repo: HostedRepoId, number: number, s: Scope): Promise<Result<string>> {
    const p = projectPath(repo);
    if (!p.ok) return p;
    const n = positive(number, 'The merge request number');
    if (!n.ok) return n;
    const base = `${p.value}/merge_requests/${n.value}`;
    const raw = await this.#client.call(
      { method: 'GET', path: `${base}/raw_diffs`, text: true },
      s,
    );
    if (raw.ok) return ok(raw.value.text);
    if (raw.error.code !== 'NotFound') return raw;
    // Older GitLab has no raw_diffs (or the merge request is unknown): /changes tells which.
    const changes = await this.#client.call({ method: 'GET', path: `${base}/changes` }, s);
    if (!changes.ok) return changes;
    const list = asArray(asObject(changes.value.json)?.['changes']);
    if (list === undefined) {
      return err(gitlabError('ParseError', 'badPayload', 'Unexpected GitLab changes: no list.'));
    }
    return mapped('changes', () => list.map(renderChange).join(''));
  }
}

function noteId(json: unknown): string | undefined {
  const o = asObject(json);
  const notes = asArray(o?.['notes']);
  const note = notes === undefined ? o : asObject(notes[notes.length - 1]);
  const id = note?.['id'];
  return typeof id === 'number' ? String(id) : undefined;
}
