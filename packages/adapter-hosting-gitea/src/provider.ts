/**
 * `HostingProviderPort` over the Gitea / Forgejo REST API v1 (`/api/v1`), personal access tokens.
 *
 * Gitea differences handled here (see the header of `index.ts` for the user-visible ones):
 * - Pull requests carry no draft flag in older servers: drafts are the `WIP:` title prefix.
 * - Issue and pull request creation take label ids, not names: names are resolved first.
 * - Issues and pull requests share the `/issues` endpoints: pull requests are filtered out.
 * - Several list filters (assignee, reviewer, head, base, search of pull requests) have no server
 *   side counterpart and are applied to each page.
 * - The review state is derived from the review list; the list view shows only requested reviews.
 */
import {
  AppError,
  abortReason,
  err,
  ok,
  type AsyncResult,
  type CallOptions,
  type Logger,
  type Result,
} from '@git-averse/kernel';

import { GiteaClient, type ApiReply, type ApiRequest, type RetryPolicy } from './client.js';
import {
  checkBranch,
  checkLogin,
  checkNumber,
  checkOwner,
  checkRef,
  clampPerPage,
  encodePath,
  invalid,
  normalizeHost,
  parseCursor,
  repoPath,
  resolveEndpoints,
  type Endpoints,
} from './config.js';
import { type ApiMessage, badPayload, isRecord, precondition, textOf } from './errors.js';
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
} from './hosting-port.js';
import {
  addWip,
  aggregateReviews,
  mapCiStatus,
  mapCurrentUser,
  mapIssue,
  mapPull,
  mapRepo,
  mapReview,
  mapSshKey,
  mapTemplate,
  type MapContext,
} from './mappers.js';

/** Options beyond the plug-in context (tests tune the retry policy). */
export interface GiteaProviderOptions {
  readonly id?: string;
  readonly retry?: Partial<RetryPolicy>;
}

const maxDiffBytes = 64 * 1024 * 1024;
const maxTemplateBytes = 1024 * 1024;
const maxTemplates = 20;
const maxLabelPages = 10;
const templateDirs: readonly string[] = ['', '.gitea', '.github', 'docs'];
const templateFile = /^pull_request_template(?:\.(?:md|markdown|txt))?$/i;
const templateInDir = /\.(?:md|markdown|txt)$/i;
const sshKeyPattern =
  /^(?:ssh-[a-z0-9-]+|ecdsa-sha2-nistp\d+|sk-[a-z0-9@.-]+) [A-Za-z0-9+/]+={0,3}(?: [^\r\n]*)?$/;

const same = (a: string, b: string): boolean => a.toLowerCase() === b.toLowerCase();

function isAbort(code: string): boolean {
  return code === 'Cancelled' || code === 'Timeout';
}

/** One Gitea / Forgejo connection. */
export class GiteaProvider implements HostingProviderPort {
  readonly id: string;
  readonly #host: string;
  readonly #extraHost: string | undefined;
  readonly #endpoints: Result<Endpoints>;
  readonly #client: GiteaClient;
  readonly #logger: Logger;

  constructor(ctx: ProviderContext, opts: GiteaProviderOptions = {}) {
    this.id = opts.id ?? 'gitea';
    this.#host = normalizeHost(ctx.host);
    this.#logger = ctx.logger;
    this.#endpoints = resolveEndpoints(ctx.host, ctx.baseUrl);
    this.#extraHost = this.#endpoints.ok
      ? normalizeHost(new URL(this.#endpoints.value.web).host)
      : undefined;
    this.#client = new GiteaClient({
      http: ctx.http,
      clock: ctx.clock,
      logger: ctx.logger,
      endpoints: this.#endpoints,
      token: (o) => ctx.token(o),
      ...(opts.retry === undefined ? {} : { retry: opts.retry }),
    });
  }

  matches(host: string): boolean {
    const h = normalizeHost(host);
    return h === this.#host || (this.#extraHost !== undefined && h === this.#extraHost);
  }

  // -------------------------------------------------------------------------------------------
  // Plumbing
  // -------------------------------------------------------------------------------------------

  #mapCtx(what: string): MapContext {
    const web = this.#endpoints.ok ? this.#endpoints.value.web : `https://${this.#host}`;
    return { host: this.#host, web, what };
  }

  #web(): string {
    return this.#endpoints.ok ? this.#endpoints.value.web : `https://${this.#host}`;
  }

  /** Performs the request and parses the JSON body. */
  async #json(req: ApiRequest, o?: CallOptions): AsyncResult<{ json: unknown; reply: ApiReply }> {
    const reply = await this.#client.call(req, o);
    if (!reply.ok) return reply;
    const json = this.#client.json(reply.value, req.what);
    if (!json.ok) return json;
    return ok({ json: json.value, reply: reply.value });
  }

  #items(json: unknown, what: string): Result<readonly unknown[]> {
    if (Array.isArray(json)) return ok(json);
    // `/repos/search` wraps its list: `{ ok: true, data: [...] }`.
    if (isRecord(json) && Array.isArray(json['data'])) return ok(json['data']);
    return err(badPayload(what, 'expected a list'));
  }

  /**
   * One page of a list endpoint. `filter` runs on the mapped items of the page (server side
   * filters Gitea lacks); the cursor is the next page number.
   */
  async #page<T>(
    req: Omit<ApiRequest, 'query'> & {
      query?: Record<string, string | number | boolean | undefined>;
    },
    page: HostedPageQuery,
    map: (raw: unknown) => Result<T | undefined>,
    o?: CallOptions,
    filter?: (item: T) => boolean,
  ): AsyncResult<HostedPage<T>> {
    const cursor = parseCursor(page.cursor);
    if (!cursor.ok) return cursor;
    const limit = clampPerPage(page.perPage);
    const res = await this.#json({ ...req, query: { ...req.query, page: cursor.value, limit } }, o);
    if (!res.ok) return res;
    const raw = this.#items(res.value.json, req.what);
    if (!raw.ok) return raw;
    const items: T[] = [];
    for (const r of raw.value) {
      const m = map(r);
      if (!m.ok) return m;
      if (m.value !== undefined && (filter === undefined || filter(m.value))) items.push(m.value);
    }
    const { nextPage, total } = res.value.reply;
    let next: number | null = nextPage;
    if (
      next === null &&
      total !== null &&
      raw.value.length > 0 &&
      cursor.value * raw.value.length < total
    )
      next = cursor.value + 1;
    return ok({ items, nextCursor: next === null ? null : String(next) });
  }

  #repoPath(id: HostedRepoId): Result<string> {
    return repoPath(id);
  }

  #mapRepoReply(res: { json: unknown }, what: string): Result<HostedRepo> {
    return mapRepo(res.json, this.#mapCtx(what));
  }

  // -------------------------------------------------------------------------------------------
  // Users and repositories
  // -------------------------------------------------------------------------------------------

  async currentUser(o?: CallOptions): AsyncResult<HostedUser> {
    const what = 'reading the current user';
    const res = await this.#json({ method: 'GET', path: '/user', what, requireAuth: true }, o);
    if (!res.ok) return res;
    return mapCurrentUser(res.value.json, this.#mapCtx(what));
  }

  async repos(query: HostedRepoQuery, o?: CallOptions): AsyncResult<HostedPage<HostedRepo>> {
    const what = 'listing repositories';
    const mapCtx = this.#mapCtx(what);
    const map = (raw: unknown): Result<HostedRepo | undefined> => mapRepo(raw, mapCtx);
    const search = query.search?.trim();
    const needle = search === undefined || search === '' ? undefined : search.toLowerCase();
    let owner: string | undefined;
    if (query.owner !== undefined) {
      const c = checkOwner(query.owner);
      if (!c.ok) return c;
      owner = c.value;
    }
    const matchesNeedle = (r: HostedRepo): boolean =>
      needle === undefined ||
      r.id.name.toLowerCase().includes(needle) ||
      r.description.toLowerCase().includes(needle);

    if (owner !== undefined) {
      const org = await this.#page(
        { method: 'GET', path: `/orgs/${encodeURIComponent(owner)}/repos`, what },
        query,
        map,
        o,
        matchesNeedle,
      );
      if (org.ok || org.error.code !== 'NotFound') return org;
      return this.#page(
        { method: 'GET', path: `/users/${encodeURIComponent(owner)}/repos`, what },
        query,
        map,
        o,
        matchesNeedle,
      );
    }
    if (query.affiliation === 'mine') {
      const me = await this.currentUser(o);
      if (!me.ok) return me;
      const login = me.value.login;
      return this.#page(
        { method: 'GET', path: '/user/repos', what, requireAuth: true },
        query,
        map,
        o,
        (r) => same(r.id.owner, login) && matchesNeedle(r),
      );
    }
    if (needle !== undefined) {
      return this.#page(
        {
          method: 'GET',
          path: '/repos/search',
          what,
          query: { q: search, sort: 'updated', order: 'desc' },
        },
        query,
        map,
        o,
      );
    }
    return this.#page(
      { method: 'GET', path: '/user/repos', what, requireAuth: true },
      query,
      map,
      o,
    );
  }

  async repo(id: HostedRepoId, o?: CallOptions): AsyncResult<HostedRepo> {
    const what = 'reading a repository';
    const p = this.#repoPath(id);
    if (!p.ok) return p;
    const res = await this.#json({ method: 'GET', path: `/repos/${p.value}`, what }, o);
    if (!res.ok) return res;
    return this.#mapRepoReply(res.value, what);
  }

  readonly forks = {
    list: async (
      repo: HostedRepoId,
      page: HostedPageQuery = {},
      o?: CallOptions,
    ): AsyncResult<HostedPage<HostedRepo>> => {
      const what = 'listing forks';
      const p = this.#repoPath(repo);
      if (!p.ok) return p;
      const mapCtx = this.#mapCtx(what);
      return this.#page(
        { method: 'GET', path: `/repos/${p.value}/forks`, what },
        page,
        (raw) => mapRepo(raw, mapCtx),
        o,
      );
    },
    create: async (
      repo: HostedRepoId,
      spec: HostedForkSpec,
      o?: CallOptions,
    ): AsyncResult<HostedRepo> => {
      const what = 'forking a repository';
      const p = this.#repoPath(repo);
      if (!p.ok) return p;
      const body: Record<string, string> = {};
      if (spec.owner !== undefined) {
        const c = checkOwner(spec.owner);
        if (!c.ok) return c;
        body['organization'] = c.value;
      }
      if (spec.name !== undefined) {
        const n = repoPath({ host: repo.host, owner: 'x', name: spec.name });
        if (!n.ok) return n;
        body['name'] = spec.name;
      }
      const res = await this.#json(
        {
          method: 'POST',
          path: `/repos/${p.value}/forks`,
          body,
          what,
          requireAuth: true,
          mapError: (r, msg) =>
            r.status === 409 ? precondition('alreadyExists', what, msg, r.status) : undefined,
        },
        o,
      );
      if (!res.ok) return res;
      return this.#mapRepoReply(res.value, what);
    },
  };

  async createRepo(spec: HostedRepoSpec, o?: CallOptions): AsyncResult<HostedRepo> {
    const what = 'creating a repository';
    const n = repoPath({ host: this.#host, owner: 'x', name: spec.name });
    if (!n.ok) return n;
    let owner: string | undefined;
    if (spec.owner !== undefined) {
      const c = checkOwner(spec.owner);
      if (!c.ok) return c;
      owner = c.value;
    }
    const body = {
      name: spec.name,
      description: spec.description ?? '',
      private: spec.private,
      auto_init: spec.initialize === true,
      ...(spec.initialize === true ? { readme: 'Default' } : {}),
    };
    const mapError = (r: { status: number }, msg: ApiMessage): AppError | undefined =>
      r.status === 409 ? precondition('alreadyExists', what, msg, r.status) : undefined;
    const send = (path: string): AsyncResult<{ json: unknown; reply: ApiReply }> =>
      this.#json({ method: 'POST', path, body, what, requireAuth: true, mapError }, o);

    let res: Awaited<ReturnType<typeof send>>;
    if (owner === undefined) {
      res = await send('/user/repos');
    } else {
      res = await send(`/orgs/${encodeURIComponent(owner)}/repos`);
      if (!res.ok && res.error.code === 'NotFound') {
        // `owner` may be the user's own namespace, which has no organisation endpoint.
        const me = await this.currentUser(o);
        if (!me.ok) return me;
        if (same(me.value.login, owner)) res = await send('/user/repos');
      }
    }
    if (!res.ok) return res;
    return this.#mapRepoReply(res.value, what);
  }

  // -------------------------------------------------------------------------------------------
  // Labels
  // -------------------------------------------------------------------------------------------

  async #listLabels(path: string, o?: CallOptions): AsyncResult<Map<string, number>> {
    const out = new Map<string, number>();
    for (let page = 1; page <= maxLabelPages; page++) {
      const res = await this.#json(
        {
          method: 'GET',
          path,
          query: { page, limit: 50 },
          what: 'listing labels',
        },
        o,
      );
      if (!res.ok) return res;
      const items = this.#items(res.value.json, 'listing labels');
      if (!items.ok) return items;
      for (const l of items.value) {
        if (!isRecord(l)) continue;
        const name = l['name'];
        const id = l['id'];
        if (typeof name === 'string' && typeof id === 'number' && !out.has(name)) out.set(name, id);
      }
      if (res.value.reply.nextPage === null) break;
    }
    return ok(out);
  }

  /** Label names to the ids Gitea wants; an unknown name is `InvalidArgument`. */
  async #labelIds(
    repo: HostedRepoId,
    repoP: string,
    names: readonly string[],
    o?: CallOptions,
  ): AsyncResult<number[]> {
    const unique = [...new Set(names)];
    if (unique.length === 0) return ok([]);
    for (const n of unique) {
      if (n.trim() === '' || n.length > 255) return err(invalid('label', 'Invalid label name.'));
    }
    const repoLabels = await this.#listLabels(`/repos/${repoP}/labels`, o);
    if (!repoLabels.ok) return repoLabels;
    let known = repoLabels.value;
    const find = (name: string): number | undefined => {
      const exact = known.get(name);
      if (exact !== undefined) return exact;
      for (const [k, v] of known) if (same(k, name)) return v;
      return undefined;
    };
    if (unique.some((n) => find(n) === undefined)) {
      // Organisation labels apply to every repository of the organisation.
      const org = await this.#listLabels(`/orgs/${encodeURIComponent(repo.owner)}/labels`, o);
      if (org.ok) known = new Map([...org.value, ...known]);
      else if (isAbort(org.error.code) || org.error.code === 'Io') return org;
    }
    const ids: number[] = [];
    const missing: string[] = [];
    for (const n of unique) {
      const id = find(n);
      if (id === undefined) missing.push(n);
      else if (!ids.includes(id)) ids.push(id);
    }
    if (missing.length > 0)
      return err(
        AppError.create({
          code: 'InvalidArgument',
          message: {
            key: 'gitea.unknownLabel',
            fallback: 'The repository has no label named {labels}.',
            params: { labels: missing.join(', ') },
          },
          details: { labels: missing },
        }),
      );
    return ok(ids);
  }

  // -------------------------------------------------------------------------------------------
  // Pull requests
  // -------------------------------------------------------------------------------------------

  readonly pullRequests = {
    list: async (
      repo: HostedRepoId,
      query: HostedPrQuery,
      o?: CallOptions,
    ): AsyncResult<HostedPage<HostedPullRequest>> => this.#listPulls(repo, query, o),
    get: async (
      repo: HostedRepoId,
      number: number,
      o?: CallOptions,
    ): AsyncResult<HostedPullRequest> => this.#getPull(repo, number, o),
    create: async (
      repo: HostedRepoId,
      spec: HostedPrSpec,
      o?: CallOptions,
    ): AsyncResult<HostedPullRequest> => this.#createPull(repo, spec, o),
    merge: async (
      repo: HostedRepoId,
      number: number,
      spec: HostedMergeSpec,
      o?: CallOptions,
    ): AsyncResult<HostedMergeResult> => this.#mergePull(repo, number, spec, o),
    review: async (
      repo: HostedRepoId,
      number: number,
      spec: HostedReviewSpec,
      o?: CallOptions,
    ): AsyncResult<HostedReview> => this.#reviewPull(repo, number, spec, o),
    diff: async (repo: HostedRepoId, number: number, o?: CallOptions): AsyncResult<string> =>
      this.#diffPull(repo, number, o),
  };

  async #listPulls(
    repo: HostedRepoId,
    query: HostedPrQuery,
    o?: CallOptions,
  ): AsyncResult<HostedPage<HostedPullRequest>> {
    const what = 'listing pull requests';
    if (o?.signal?.aborted === true) return err(abortReason(o.signal));
    const p = this.#repoPath(repo);
    if (!p.ok) return p;
    const state = query.state ?? 'open';
    const filters = { author: query.author, assignee: query.assignee, reviewer: query.reviewer };
    for (const [k, v] of Object.entries(filters)) {
      if (v === undefined) continue;
      const c = checkLogin(v, k);
      if (!c.ok) return c;
    }
    let headOwner: string | undefined;
    let headBranch: string | undefined;
    if (query.head !== undefined) {
      const colon = query.head.indexOf(':');
      if (colon >= 0) {
        headOwner = query.head.slice(0, colon);
        headBranch = query.head.slice(colon + 1);
        const c = checkOwner(headOwner);
        if (!c.ok) return c;
      } else headBranch = query.head;
      const b = checkBranch(headBranch);
      if (!b.ok) return b;
    }
    if (query.base !== undefined) {
      const b = checkRef(query.base);
      if (!b.ok) return b;
    }
    const needle = query.search?.trim().toLowerCase();
    const mapCtx = this.#mapCtx(what);
    const base = query.base;
    return this.#page<HostedPullRequest>(
      {
        method: 'GET',
        path: `/repos/${p.value}/pulls`,
        what,
        query: {
          state: state === 'open' ? 'open' : state === 'all' ? 'all' : 'closed',
          sort: 'recentupdate',
          poster: query.author,
        },
      },
      query,
      (raw) => mapPull(raw, mapCtx),
      o,
      (pr) => {
        if (state === 'closed' && pr.state === 'merged') return false;
        if (state === 'merged' && pr.state !== 'merged') return false;
        if (query.author !== undefined && !same(pr.author.login, query.author)) return false;
        if (
          query.assignee !== undefined &&
          !pr.assignees.some((a) => same(a.login, query.assignee ?? ''))
        )
          return false;
        if (
          query.reviewer !== undefined &&
          !pr.reviewers.some((a) => same(a.login, query.reviewer ?? ''))
        )
          return false;
        if (headBranch !== undefined) {
          if (pr.head.ref !== headBranch) return false;
          if (
            headOwner !== undefined &&
            !(pr.head.repo !== null && same(pr.head.repo.owner, headOwner))
          )
            return false;
        }
        if (base !== undefined && pr.base.ref !== base) return false;
        if (
          needle !== undefined &&
          needle !== '' &&
          !pr.title.toLowerCase().includes(needle) &&
          !pr.body.toLowerCase().includes(needle)
        )
          return false;
        return true;
      },
    );
  }

  async #getPull(
    repo: HostedRepoId,
    number: number,
    o?: CallOptions,
  ): AsyncResult<HostedPullRequest> {
    const what = 'reading a pull request';
    const p = this.#repoPath(repo);
    if (!p.ok) return p;
    const n = checkNumber(number);
    if (!n.ok) return n;
    const res = await this.#json(
      { method: 'GET', path: `/repos/${p.value}/pulls/${number}`, what },
      o,
    );
    if (!res.ok) return res;
    const pr = mapPull(res.value.json, this.#mapCtx(what));
    if (!pr.ok) return pr;
    if (pr.value.state !== 'open') return pr;
    // The review state needs the review list; failing to read it must not hide the pull request.
    const reviews = await this.#json(
      {
        method: 'GET',
        path: `/repos/${p.value}/pulls/${number}/reviews`,
        query: { limit: 50 },
        what: 'reading pull request reviews',
      },
      o,
    );
    if (!reviews.ok) {
      if (isAbort(reviews.error.code)) return reviews;
      this.#logger.debug('gitea.reviewsUnavailable', { code: reviews.error.code });
      return pr;
    }
    const list = Array.isArray(reviews.value.json) ? reviews.value.json : [];
    return ok({
      ...pr.value,
      reviewState: aggregateReviews(list, pr.value.reviewers.length),
    });
  }

  async #createPull(
    repo: HostedRepoId,
    spec: HostedPrSpec,
    o?: CallOptions,
  ): AsyncResult<HostedPullRequest> {
    const what = 'creating a pull request';
    const p = this.#repoPath(repo);
    if (!p.ok) return p;
    if (spec.title.trim() === '')
      return err(invalid('pr.title', 'The pull request needs a title.'));
    const b = checkBranch(spec.head.branch);
    if (!b.ok) return b;
    const base = checkRef(spec.base);
    if (!base.ok) return base;
    for (const l of [...spec.reviewers, ...spec.assignees]) {
      const c = checkLogin(l, 'user');
      if (!c.ok) return c;
    }
    let head = spec.head.branch;
    if (spec.head.repo !== undefined) {
      const hp = this.#repoPath(spec.head.repo);
      if (!hp.ok) return hp;
      if (!(same(spec.head.repo.owner, repo.owner) && same(spec.head.repo.name, repo.name)))
        head = `${spec.head.repo.owner}:${spec.head.branch}`;
    }
    const labels = await this.#labelIds(repo, p.value, spec.labels, o);
    if (!labels.ok) return labels;

    const created = await this.#json(
      {
        method: 'POST',
        path: `/repos/${p.value}/pulls`,
        body: {
          title: spec.draft ? addWip(spec.title) : spec.title,
          body: spec.body,
          head,
          base: spec.base,
          ...(spec.assignees.length > 0 ? { assignees: spec.assignees } : {}),
          ...(labels.value.length > 0 ? { labels: labels.value } : {}),
        },
        what,
        requireAuth: true,
        mapError: (r, msg) =>
          r.status === 409 ? precondition('alreadyExists', what, msg, r.status) : undefined,
      },
      o,
    );
    if (!created.ok) return created;
    const pr = mapPull(created.value.json, this.#mapCtx(what));
    if (!pr.ok || spec.reviewers.length === 0) return pr;

    const requested = await this.#json(
      {
        method: 'POST',
        path: `/repos/${p.value}/pulls/${pr.value.number}/requested_reviewers`,
        body: { reviewers: spec.reviewers },
        what: 'requesting reviewers',
        requireAuth: true,
      },
      o,
    );
    if (!requested.ok) {
      await this.#rollbackPull(p.value, pr.value.number);
      return requested;
    }
    // The pull request exists either way: a failed read-back only costs the refreshed fields.
    const fresh = await this.#getPull(repo, pr.value.number, o);
    return fresh.ok ? fresh : ok(withReviewers(pr.value, spec.reviewers));
  }

  /** Closes a pull request this adapter just opened (best effort, never cancelled). */
  async #rollbackPull(repoP: string, number: number): Promise<void> {
    const res = await this.#json(
      {
        method: 'PATCH',
        path: `/repos/${repoP}/pulls/${number}`,
        body: { state: 'closed' },
        what: 'closing a pull request after a failed step',
        requireAuth: true,
      },
      { timeoutMs: 10_000 },
    );
    if (!res.ok) this.#logger.warn('gitea.rollbackFailed', { number, code: res.error.code });
  }

  async #mergePull(
    repo: HostedRepoId,
    number: number,
    spec: HostedMergeSpec,
    o?: CallOptions,
  ): AsyncResult<HostedMergeResult> {
    const what = 'merging a pull request';
    const p = this.#repoPath(repo);
    if (!p.ok) return p;
    const n = checkNumber(number);
    if (!n.ok) return n;
    const expected = spec.expectedHeadSha?.trim().toLowerCase();
    if (expected !== undefined && !/^[0-9a-f]{7,64}$/.test(expected))
      return err(invalid('merge.sha', 'The expected head commit is not a valid object id.'));
    // Gitea compares `head_commit_id` exactly, so the full head of the read-back is sent.
    let headCommit: string | undefined;
    if (expected !== undefined) {
      const current = await this.#getPull(repo, number, o);
      if (!current.ok) return current;
      const head = current.value.head.sha.toLowerCase();
      if (current.value.state !== 'open')
        return err(
          precondition(
            current.value.state === 'merged' ? 'alreadyMerged' : 'closed',
            what,
            { message: `The pull request is ${current.value.state}.`, errors: [] },
            409,
          ),
        );
      if (head === '' || !head.startsWith(expected))
        return err(
          precondition(
            'headChanged',
            what,
            { message: 'The head of the pull request changed.', errors: [] },
            409,
          ),
        );
      headCommit = head;
    }
    const res = await this.#client.call(
      {
        method: 'POST',
        path: `/repos/${p.value}/pulls/${number}/merge`,
        body: {
          Do: spec.method,
          ...(spec.title === undefined ? {} : { MergeTitleField: spec.title }),
          ...(spec.message === undefined ? {} : { MergeMessageField: spec.message }),
          ...(spec.deleteBranch === true ? { delete_branch_after_merge: true } : {}),
          ...(headCommit === undefined ? {} : { head_commit_id: headCommit }),
        },
        what,
        requireAuth: true,
        mapError: (r, msg) => {
          const text = msg.message;
          if (r.status === 405)
            return precondition(
              /work in progress|\bwip\b|draft/i.test(text) ? 'draft' : 'notMergeable',
              what,
              msg,
              r.status,
            );
          if (r.status === 409)
            return precondition(
              /head|out.?of.?date|mismatch|changed/i.test(text) ? 'headChanged' : 'conflict',
              what,
              msg,
              r.status,
            );
          return undefined;
        },
      },
      o,
    );
    if (!res.ok) return res;
    // The merge answers with an empty body; the merge commit is read back (best effort).
    const after = await this.#json(
      {
        method: 'GET',
        path: `/repos/${p.value}/pulls/${number}`,
        what: 'reading the merged pull request',
      },
      o,
    );
    let sha: string | null = null;
    if (after.ok && isRecord(after.value.json)) {
      const m = after.value.json['merge_commit_sha'];
      if (typeof m === 'string' && m !== '') sha = m;
    }
    return ok({ merged: true, sha });
  }

  async #reviewPull(
    repo: HostedRepoId,
    number: number,
    spec: HostedReviewSpec,
    o?: CallOptions,
  ): AsyncResult<HostedReview> {
    const what = 'submitting a review';
    const p = this.#repoPath(repo);
    if (!p.ok) return p;
    const n = checkNumber(number);
    if (!n.ok) return n;
    if (spec.event === 'comment' && spec.body.trim() === '' && spec.comments.length === 0)
      return err(invalid('review.empty', 'A comment review needs a body or line comments.'));
    const comments: Record<string, unknown>[] = [];
    for (const c of spec.comments) {
      if (c.path === '' || c.path.includes('\0') || !Number.isSafeInteger(c.line) || c.line < 1)
        return err(invalid('review.comment', 'Invalid review comment position.'));
      const body =
        c.suggestion === undefined
          ? c.body
          : `${c.body}\n\n\`\`\`suggestion\n${c.suggestion}\n\`\`\``;
      comments.push({
        path: c.path,
        body,
        ...(c.side === 'left' ? { old_position: c.line } : { new_position: c.line }),
      });
    }
    const event =
      spec.event === 'approve'
        ? 'APPROVED'
        : spec.event === 'requestChanges'
          ? 'REQUEST_CHANGES'
          : 'COMMENT';
    const res = await this.#json(
      {
        method: 'POST',
        path: `/repos/${p.value}/pulls/${number}/reviews`,
        body: { event, body: spec.body, ...(comments.length > 0 ? { comments } : {}) },
        what,
        requireAuth: true,
      },
      o,
    );
    if (!res.ok) return res;
    return mapReview(res.value.json, this.#mapCtx(what), spec.event);
  }

  async #diffPull(repo: HostedRepoId, number: number, o?: CallOptions): AsyncResult<string> {
    const what = 'reading a pull request diff';
    const p = this.#repoPath(repo);
    if (!p.ok) return p;
    const n = checkNumber(number);
    if (!n.ok) return n;
    const res = await this.#client.call(
      {
        method: 'GET',
        path: `/repos/${p.value}/pulls/${number}.diff`,
        accept: 'text/plain',
        what,
        maxResponseBytes: maxDiffBytes,
      },
      o,
    );
    if (!res.ok) return res;
    return ok(textOf(res.value.body));
  }

  // -------------------------------------------------------------------------------------------
  // Issues
  // -------------------------------------------------------------------------------------------

  readonly issues = {
    list: async (
      repo: HostedRepoId,
      query: HostedIssueQuery,
      o?: CallOptions,
    ): AsyncResult<HostedPage<HostedIssue>> => this.#listIssues(repo, query, o),
    get: async (repo: HostedRepoId, number: number, o?: CallOptions): AsyncResult<HostedIssue> =>
      this.#getIssue(repo, number, o),
    create: async (
      repo: HostedRepoId,
      spec: HostedIssueSpec,
      o?: CallOptions,
    ): AsyncResult<HostedIssue> => this.#createIssue(repo, spec, o),
    update: async (
      repo: HostedRepoId,
      number: number,
      patch: HostedIssuePatch,
      o?: CallOptions,
    ): AsyncResult<HostedIssue> => this.#updateIssue(repo, number, patch, o),
  };

  async #listIssues(
    repo: HostedRepoId,
    query: HostedIssueQuery,
    o?: CallOptions,
  ): AsyncResult<HostedPage<HostedIssue>> {
    const what = 'listing issues';
    if (o?.signal?.aborted === true) return err(abortReason(o.signal));
    const p = this.#repoPath(repo);
    if (!p.ok) return p;
    for (const [k, v] of [
      ['assignee', query.assignee],
      ['author', query.author],
    ] as const) {
      if (v === undefined) continue;
      const c = checkLogin(v, k);
      if (!c.ok) return c;
    }
    for (const l of query.labels ?? []) {
      if (l.trim() === '' || l.includes(',') || l.length > 255)
        return err(invalid('label', 'Invalid label name.'));
    }
    const mapCtx = this.#mapCtx(what);
    const search = query.search?.trim();
    return this.#page<HostedIssue>(
      {
        method: 'GET',
        path: `/repos/${p.value}/issues`,
        what,
        query: {
          type: 'issues',
          state: query.state ?? 'open',
          labels:
            query.labels === undefined || query.labels.length === 0
              ? undefined
              : query.labels.join(','),
          q: search === undefined || search === '' ? undefined : search,
          created_by: query.author,
          assigned_by: query.assignee,
        },
      },
      query,
      (raw) => mapIssue(raw, mapCtx),
      o,
    );
  }

  async #getIssue(repo: HostedRepoId, number: number, o?: CallOptions): AsyncResult<HostedIssue> {
    const what = 'reading an issue';
    const p = this.#repoPath(repo);
    if (!p.ok) return p;
    const n = checkNumber(number);
    if (!n.ok) return n;
    const res = await this.#json(
      { method: 'GET', path: `/repos/${p.value}/issues/${number}`, what },
      o,
    );
    if (!res.ok) return res;
    const issue = mapIssue(res.value.json, this.#mapCtx(what));
    if (!issue.ok) return issue;
    if (issue.value === undefined)
      return err(
        AppError.create({
          code: 'NotFound',
          message: {
            key: 'gitea.notAnIssue',
            fallback: '#{number} is a pull request, not an issue.',
            params: { number },
          },
          details: { number, what },
        }),
      );
    return ok(issue.value);
  }

  async #createIssue(
    repo: HostedRepoId,
    spec: HostedIssueSpec,
    o?: CallOptions,
  ): AsyncResult<HostedIssue> {
    const what = 'creating an issue';
    const p = this.#repoPath(repo);
    if (!p.ok) return p;
    if (spec.title.trim() === '') return err(invalid('issue.title', 'The issue needs a title.'));
    for (const a of spec.assignees) {
      const c = checkLogin(a, 'assignee');
      if (!c.ok) return c;
    }
    const labels = await this.#labelIds(repo, p.value, spec.labels, o);
    if (!labels.ok) return labels;
    const res = await this.#json(
      {
        method: 'POST',
        path: `/repos/${p.value}/issues`,
        body: {
          title: spec.title,
          body: spec.body,
          ...(labels.value.length > 0 ? { labels: labels.value } : {}),
          ...(spec.assignees.length > 0 ? { assignees: spec.assignees } : {}),
        },
        what,
        requireAuth: true,
      },
      o,
    );
    if (!res.ok) return res;
    const issue = mapIssue(res.value.json, this.#mapCtx(what));
    if (!issue.ok) return issue;
    return issue.value === undefined
      ? err(badPayload(what, 'created a pull request'))
      : ok(issue.value);
  }

  async #updateIssue(
    repo: HostedRepoId,
    number: number,
    patch: HostedIssuePatch,
    o?: CallOptions,
  ): AsyncResult<HostedIssue> {
    const what = 'updating an issue';
    const p = this.#repoPath(repo);
    if (!p.ok) return p;
    const n = checkNumber(number);
    if (!n.ok) return n;
    if (patch.title?.trim() === '') return err(invalid('issue.title', 'The issue needs a title.'));
    for (const a of patch.assignees ?? []) {
      const c = checkLogin(a, 'assignee');
      if (!c.ok) return c;
    }
    const fields: Record<string, unknown> = {};
    if (patch.title !== undefined) fields['title'] = patch.title;
    if (patch.body !== undefined) fields['body'] = patch.body;
    if (patch.state !== undefined) fields['state'] = patch.state;
    if (patch.assignees !== undefined) fields['assignees'] = patch.assignees;
    const hasFields = Object.keys(fields).length > 0;
    const labelNames = patch.labels;

    if (!hasFields && labelNames === undefined) return this.#getIssue(repo, number, o);

    // Resolve every input before the first write, so a bad label changes nothing.
    let labelIds: number[] | undefined;
    if (labelNames !== undefined) {
      const ids = await this.#labelIds(repo, p.value, labelNames, o);
      if (!ids.ok) return ids;
      labelIds = ids.value;
    }
    // The previous values make a rollback possible when the second write fails.
    let previous: HostedIssue | undefined;
    if (hasFields && labelIds !== undefined) {
      const before = await this.#getIssue(repo, number, o);
      if (!before.ok) return before;
      previous = before.value;
    }

    let result: Result<HostedIssue> | undefined;
    if (hasFields) {
      const res = await this.#json(
        {
          method: 'PATCH',
          path: `/repos/${p.value}/issues/${number}`,
          body: fields,
          what,
          requireAuth: true,
        },
        o,
      );
      if (!res.ok) return res;
      const m = mapIssue(res.value.json, this.#mapCtx(what));
      if (!m.ok) return m;
      if (m.value === undefined)
        return err(
          AppError.create({
            code: 'NotFound',
            message: {
              key: 'gitea.notAnIssue',
              fallback: '#{number} is a pull request, not an issue.',
              params: { number },
            },
            details: { number, what },
          }),
        );
      result = ok(m.value);
    }
    if (labelIds === undefined) return result ?? this.#getIssue(repo, number, o);

    const put = await this.#json(
      {
        method: 'PUT',
        path: `/repos/${p.value}/issues/${number}/labels`,
        body: { labels: labelIds },
        what: 'replacing issue labels',
        requireAuth: true,
      },
      o,
    );
    if (!put.ok) {
      if (previous !== undefined) await this.#rollbackIssue(p.value, number, previous, patch);
      return put;
    }
    return this.#getIssue(repo, number, o);
  }

  /** Restores the fields a failed `update` changed (best effort, never cancelled). */
  async #rollbackIssue(
    repoP: string,
    number: number,
    previous: HostedIssue,
    patch: HostedIssuePatch,
  ): Promise<void> {
    const back: Record<string, unknown> = {};
    if (patch.title !== undefined) back['title'] = previous.title;
    if (patch.body !== undefined) back['body'] = previous.body;
    if (patch.state !== undefined) back['state'] = previous.state;
    if (patch.assignees !== undefined) back['assignees'] = previous.assignees.map((a) => a.login);
    const res = await this.#json(
      {
        method: 'PATCH',
        path: `/repos/${repoP}/issues/${number}`,
        body: back,
        what: 'restoring an issue after a failed step',
        requireAuth: true,
      },
      { timeoutMs: 10_000 },
    );
    if (!res.ok) this.#logger.warn('gitea.rollbackFailed', { number, code: res.error.code });
  }

  // -------------------------------------------------------------------------------------------
  // CI, templates, keys
  // -------------------------------------------------------------------------------------------

  async ciStatus(repo: HostedRepoId, ref: string, o?: CallOptions): AsyncResult<HostedCiStatus> {
    const what = 'reading the CI status';
    const p = this.#repoPath(repo);
    if (!p.ok) return p;
    const r = checkRef(ref);
    if (!r.ok) return r;
    const res = await this.#json(
      {
        method: 'GET',
        path: `/repos/${p.value}/commits/${encodePath(ref)}/status`,
        query: { limit: 50 },
        what,
      },
      o,
    );
    if (!res.ok) return res;
    return mapCiStatus(res.value.json, this.#mapCtx(what), `${this.#web()}/${p.value}`);
  }

  async templates(repo: HostedRepoId, o?: CallOptions): AsyncResult<readonly HostedPrTemplate[]> {
    const what = 'reading pull request templates';
    const p = this.#repoPath(repo);
    if (!p.ok) return p;
    const out: HostedPrTemplate[] = [];
    let haveDefault = false;

    const list = async (dir: string): AsyncResult<readonly Record<string, unknown>[]> => {
      const path =
        dir === '' ? `/repos/${p.value}/contents` : `/repos/${p.value}/contents/${encodePath(dir)}`;
      const res = await this.#json({ method: 'GET', path, what }, o);
      if (!res.ok) return res.error.code === 'NotFound' ? ok([]) : res;
      const arr = Array.isArray(res.value.json) ? res.value.json : [];
      return ok(arr.filter(isRecord));
    };
    const read = async (path: string): AsyncResult<string | undefined> => {
      const res = await this.#client.call(
        {
          method: 'GET',
          path: `/repos/${p.value}/raw/${encodePath(path)}`,
          accept: 'text/plain',
          what,
          maxResponseBytes: maxTemplateBytes,
        },
        o,
      );
      if (!res.ok) return res.error.code === 'NotFound' ? ok(undefined) : res;
      return ok(textOf(res.value.body));
    };

    for (const dir of templateDirs) {
      if (out.length >= maxTemplates) break;
      const entries = await list(dir);
      if (!entries.ok) return entries;
      for (const e of entries.value) {
        const name = typeof e['name'] === 'string' ? e['name'] : '';
        const path = typeof e['path'] === 'string' ? e['path'] : name;
        if (name === '' || path.includes('..')) continue;
        if (e['type'] === 'file' && templateFile.test(name)) {
          if (haveDefault) continue;
          const text = await read(path);
          if (!text.ok) return text;
          if (text.value === undefined) continue;
          haveDefault = true;
          out.push(mapTemplate('default', text.value));
        } else if (e['type'] === 'dir' && /^pull_request_template$/i.test(name)) {
          const files = await list(path);
          if (!files.ok) return files;
          for (const f of files.value) {
            const fname = typeof f['name'] === 'string' ? f['name'] : '';
            const fpath = typeof f['path'] === 'string' ? f['path'] : '';
            if (
              f['type'] !== 'file' ||
              !templateInDir.test(fname) ||
              fpath === '' ||
              fpath.includes('..')
            )
              continue;
            if (out.length >= maxTemplates) break;
            const text = await read(fpath);
            if (!text.ok) return text;
            if (text.value !== undefined && !out.some((t) => t.name === fname))
              out.push(mapTemplate(fname, text.value));
          }
        }
      }
    }
    return ok(out);
  }

  async uploadSshKey(title: string, publicKey: string, o?: CallOptions): AsyncResult<HostedSshKey> {
    const what = 'uploading an SSH key';
    // eslint-disable-next-line no-control-regex -- control characters are exactly what is refused
    if (title.trim() === '' || title.length > 255 || /[\u0000-\u001f\u007f]/.test(title))
      return err(invalid('key.title', 'Invalid SSH key title.'));
    const key = publicKey.trim();
    if (key.length > 16_384 || !sshKeyPattern.test(key))
      return err(invalid('key.format', 'The SSH public key is not in OpenSSH format.'));
    const res = await this.#json(
      {
        method: 'POST',
        path: '/user/keys',
        body: { title, key, read_only: false },
        what,
        requireAuth: true,
        mapError: (r, msg) =>
          r.status === 422 && /already|has been used|exists/i.test(msg.message)
            ? precondition('alreadyExists', what, msg, r.status)
            : undefined,
      },
      o,
    );
    if (!res.ok) return res;
    return mapSshKey(res.value.json, this.#mapCtx(what));
  }
}

function withReviewers(pr: HostedPullRequest, reviewers: readonly string[]): HostedPullRequest {
  return {
    ...pr,
    reviewers: reviewers.map((login) => ({ login })),
    reviewState: 'reviewRequired',
  };
}
