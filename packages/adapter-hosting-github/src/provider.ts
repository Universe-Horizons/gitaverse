/**
 * `GithubProvider`: one connection (host, token source) implementing `HostingProviderPort` on the
 * GitHub REST API v3 (pull request review state and mergeability fallback through GraphQL).
 */
import {
  AppError,
  err,
  ok,
  type AsyncResult,
  type CallOptions,
  type Result,
} from '@git-averse/kernel';

import { GithubClient, type ClientDeps } from './client.js';
import {
  checkLogin,
  checkNumber,
  checkRef,
  clampPerPage,
  encodePath,
  invalid,
  isDotCom,
  normalizeHost,
  parseCursor,
  repoPath,
  validLogin,
} from './config.js';
import { badPayload, precondition, textOf, type ApiMessage } from './errors.js';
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
  buildCiStatus,
  isPullRequestEntry,
  mapCheckRuns,
  mapIssue,
  mapPr,
  mapRepo,
  mapStatuses,
  mapUser,
  rec,
  reviewStateOf,
} from './mappers.js';

const searchConcurrency = 5;
const maxCheckPages = 5;
const maxTemplates = 20;
const sshKeyPattern =
  /^(ssh-[a-z0-9-]+|ecdsa-sha2-nistp\d+|sk-[a-z0-9@.-]+) [A-Za-z0-9+/=]+( [^\r\n]*)?$/;

const reviewEvents = {
  approve: 'APPROVE',
  requestChanges: 'REQUEST_CHANGES',
  comment: 'COMMENT',
} as const;

const failText = (msg: ApiMessage): string => [msg.message, ...msg.errors].join(' ');

/** Unwraps a `Result` inside an async function: returns the error from the caller. */
function bad<T>(r: Result<T>): r is { readonly ok: false; readonly error: AppError } {
  return !r.ok;
}

interface ListOptions<T> {
  /** The array of a payload (default: the payload itself). */
  readonly extract?: (json: unknown) => readonly unknown[] | undefined;
  /** Drops mapped items (client-side filtering; the page may come back shorter). */
  readonly keep?: (item: T, raw: unknown) => boolean;
  readonly mapError?: (
    res: { status: number; headers: Readonly<Record<string, string>>; body: Uint8Array },
    msg: ApiMessage,
  ) => AppError | undefined;
}

const quote = (s: string): string => `"${s.replace(/"/g, '')}"`;
const oneLine = (s: string): string => s.replace(/[\r\n]+/g, ' ').trim();

/**
 * Free search text that cannot add search qualifiers: GitHub ORs repeated `repo:`/`user:`
 * qualifiers, so `x repo:other/secret` would widen the scope to another repository. Double quotes
 * are dropped and every word containing `:` is quoted, which GitHub treats as plain text.
 */
export function searchText(s: string): string {
  return oneLine(s.replace(/"/g, ' '))
    .split(/\s+/)
    .filter((w) => w !== '')
    .map((w) => (w.includes(':') ? `"${w}"` : w))
    .join(' ');
}

export class GithubProvider implements HostingProviderPort {
  readonly id = 'github';
  readonly #client: GithubClient;
  readonly #host: string;
  readonly #ctx: ProviderContext;

  constructor(ctx: ProviderContext, deps: Pick<ClientDeps, 'endpoints' | 'retry'>) {
    this.#ctx = ctx;
    this.#host = normalizeHost(ctx.host);
    this.#client = new GithubClient({
      http: ctx.http,
      clock: ctx.clock,
      logger: ctx.logger,
      token: (o) => ctx.token(o),
      ...deps,
    });
  }

  matches(host: string): boolean {
    const h = normalizeHost(host);
    return h === this.#host || (isDotCom(this.#host) && isDotCom(h));
  }

  // ---- users and repositories ----------------------------------------------------------

  async currentUser(o?: CallOptions): AsyncResult<HostedUser> {
    return this.#one(
      { method: 'GET', path: '/user', what: 'reading the current user', requireAuth: true },
      (x) => mapUser(x),
      o,
    );
  }

  async repos(query: HostedRepoQuery, o?: CallOptions): AsyncResult<HostedPage<HostedRepo>> {
    const what = 'listing repositories';
    const map = (x: unknown): Result<HostedRepo> => mapRepo(x, this.#host);
    const owner = query.owner;
    if (owner !== undefined) {
      const c = checkLogin(owner, 'owner');
      if (bad(c)) return c;
    }
    const search = query.search === undefined ? '' : searchText(query.search);
    if (search !== '' && query.affiliation === 'mine') {
      const me = owner ?? (await this.currentUser(o));
      if (typeof me !== 'string' && bad(me)) return me;
      const user = typeof me === 'string' ? me : me.value.login;
      return this.#list(
        '/search/repositories',
        { q: `${search} in:name user:${user}`, sort: 'updated' },
        query,
        what,
        map,
        o,
        {
          extract: (j) => asArray(rec(j)?.['items']),
        },
      );
    }
    if (search !== '' && owner !== undefined) {
      return this.#list(
        '/search/repositories',
        { q: `${search} in:name user:${owner}`, sort: 'updated' },
        query,
        what,
        map,
        o,
        {
          extract: (j) => asArray(rec(j)?.['items']),
        },
      );
    }
    const needle = query.search === undefined ? '' : oneLine(query.search).toLowerCase();
    const keep =
      needle === ''
        ? undefined
        : (r: HostedRepo): boolean =>
            r.id.name.toLowerCase().includes(needle) ||
            r.description.toLowerCase().includes(needle);
    const opts: ListOptions<HostedRepo> = keep === undefined ? {} : { keep };
    if (owner !== undefined) {
      const org = await this.#list(
        `/orgs/${encodeURIComponent(owner)}/repos`,
        { type: 'all', sort: 'pushed' },
        query,
        what,
        map,
        o,
        opts,
      );
      if (org.ok || org.error.code !== 'NotFound') return org;
      return this.#list(
        `/users/${encodeURIComponent(owner)}/repos`,
        { type: 'owner', sort: 'pushed' },
        query,
        what,
        map,
        o,
        opts,
      );
    }
    const affiliation =
      query.affiliation === 'mine' ? 'owner' : 'owner,collaborator,organization_member';
    return this.#list('/user/repos', { affiliation, sort: 'pushed' }, query, what, map, o, opts);
  }

  async repo(id: HostedRepoId, o?: CallOptions): AsyncResult<HostedRepo> {
    const p = repoPath(id);
    if (bad(p)) return p;
    return this.#one(
      { method: 'GET', path: `/repos/${p.value}`, what: 'reading a repository' },
      (x) => mapRepo(x, this.#host),
      o,
    );
  }

  readonly forks = {
    list: async (
      repo: HostedRepoId,
      page: HostedPageQuery = {},
      o?: CallOptions,
    ): AsyncResult<HostedPage<HostedRepo>> => {
      const p = repoPath(repo);
      if (bad(p)) return p;
      return this.#list(
        `/repos/${p.value}/forks`,
        { sort: 'newest' },
        page,
        'listing forks',
        (x) => mapRepo(x, this.#host),
        o,
      );
    },
    create: async (
      repo: HostedRepoId,
      spec: HostedForkSpec,
      o?: CallOptions,
    ): AsyncResult<HostedRepo> => {
      const p = repoPath(repo);
      if (bad(p)) return p;
      if (spec.owner !== undefined && !validLogin(spec.owner))
        return err(invalid('owner', 'Invalid fork owner.'));
      if (spec.name !== undefined) {
        const n = repoPath({ ...repo, name: spec.name });
        if (bad(n)) return n;
      }
      return this.#one(
        {
          method: 'POST',
          path: `/repos/${p.value}/forks`,
          body: {
            ...(spec.owner === undefined ? {} : { organization: spec.owner }),
            ...(spec.name === undefined ? {} : { name: spec.name }),
          },
          what: 'forking a repository',
          requireAuth: true,
        },
        (x) => mapRepo(x, this.#host),
        o,
      );
    },
  };

  async createRepo(spec: HostedRepoSpec, o?: CallOptions): AsyncResult<HostedRepo> {
    const n = repoPath({ host: this.#host, owner: 'x', name: spec.name });
    if (bad(n)) return n;
    if (spec.owner !== undefined && !validLogin(spec.owner))
      return err(invalid('owner', 'Invalid repository owner.'));
    return this.#one(
      {
        method: 'POST',
        path:
          spec.owner === undefined
            ? '/user/repos'
            : `/orgs/${encodeURIComponent(spec.owner)}/repos`,
        body: {
          name: spec.name,
          ...(spec.description === undefined ? {} : { description: spec.description }),
          private: spec.private,
          auto_init: spec.initialize === true,
        },
        what: 'creating a repository',
        requireAuth: true,
        mapError: (res, msg) =>
          res.status === 422 && /already exists/i.test(failText(msg))
            ? precondition('alreadyExists', 'creating a repository', msg, res.status)
            : undefined,
      },
      (x) => mapRepo(x, this.#host),
      o,
    );
  }

  // ---- pull requests -------------------------------------------------------------------

  readonly pullRequests = {
    list: (repo: HostedRepoId, query: HostedPrQuery, o?: CallOptions) =>
      this.#listPulls(repo, query, o),
    get: (repo: HostedRepoId, number: number, o?: CallOptions) => this.#getPull(repo, number, o),
    create: (repo: HostedRepoId, spec: HostedPrSpec, o?: CallOptions) =>
      this.#createPull(repo, spec, o),
    merge: (repo: HostedRepoId, number: number, spec: HostedMergeSpec, o?: CallOptions) =>
      this.#mergePull(repo, number, spec, o),
    review: (repo: HostedRepoId, number: number, spec: HostedReviewSpec, o?: CallOptions) =>
      this.#review(repo, number, spec, o),
    diff: (repo: HostedRepoId, number: number, o?: CallOptions) => this.#diff(repo, number, o),
  };

  async #listPulls(
    repo: HostedRepoId,
    query: HostedPrQuery,
    o?: CallOptions,
  ): AsyncResult<HostedPage<HostedPullRequest>> {
    const what = 'listing pull requests';
    const p = repoPath(repo);
    if (bad(p)) return p;
    const state = query.state ?? 'open';
    for (const [v, w] of [
      [query.author, 'author'],
      [query.assignee, 'assignee'],
      [query.reviewer, 'reviewer'],
    ] as const) {
      if (v !== undefined) {
        const c = checkLogin(v, w);
        if (bad(c)) return c;
      }
    }
    const head = this.#headFilter(repo, query.head);
    if (bad(head)) return head;
    if (query.base !== undefined) {
      const c = checkRef(query.base);
      if (bad(c)) return c;
    }
    const search = query.search === undefined ? '' : searchText(query.search);
    const map = (x: unknown): Result<HostedPullRequest> => mapPr(x, this.#host);

    const needsSearch =
      search !== '' ||
      query.author !== undefined ||
      query.assignee !== undefined ||
      query.reviewer !== undefined ||
      state === 'merged';
    if (!needsSearch) {
      return this.#list(
        `/repos/${p.value}/pulls`,
        {
          state: state === 'all' ? 'all' : state === 'closed' ? 'closed' : 'open',
          sort: 'created',
          direction: 'desc',
          ...(head.value === undefined ? {} : { head: head.value }),
          ...(query.base === undefined ? {} : { base: query.base }),
        },
        query,
        what,
        map,
        o,
        state === 'closed' ? { keep: (pr) => pr.state !== 'merged' } : {},
      );
    }
    const q = [
      `repo:${repo.owner}/${repo.name}`,
      'is:pr',
      state === 'open'
        ? 'is:open'
        : state === 'closed'
          ? 'is:closed is:unmerged'
          : state === 'merged'
            ? 'is:merged'
            : '',
      query.author === undefined ? '' : `author:${query.author}`,
      query.assignee === undefined ? '' : `assignee:${query.assignee}`,
      query.reviewer === undefined ? '' : `review-requested:${query.reviewer}`,
      head.value === undefined
        ? ''
        : `head:${head.value.includes(':') ? (head.value.split(':')[1] ?? '') : head.value}`,
      query.base === undefined ? '' : `base:${query.base}`,
      search,
    ]
      .filter((s) => s !== '')
      .join(' ');
    const found = await this.#list(
      '/search/issues',
      { q, sort: 'created', order: 'desc' },
      query,
      what,
      (x) => {
        const n = rec(x)?.['number'];
        return typeof n === 'number'
          ? ok(n)
          : err(badPayload(what, 'search result without number'));
      },
      o,
      { extract: (j) => asArray(rec(j)?.['items']) },
    );
    if (bad(found)) return found;
    // Search results lack branches and mergeability: fetch each pull request in full.
    const full = await this.#pool(found.value.items, async (n) => this.#fetchPull(p.value, n, o));
    if (bad(full)) return full;
    return ok({ items: full.value, nextCursor: found.value.nextCursor });
  }

  #headFilter(repo: HostedRepoId, head: string | undefined): Result<string | undefined> {
    if (head === undefined) return ok(undefined);
    const i = head.indexOf(':');
    const owner = i === -1 ? repo.owner : head.slice(0, i);
    const branch = i === -1 ? head : head.slice(i + 1);
    const o = checkLogin(owner, 'head owner');
    if (bad(o)) return o;
    const b = checkRef(branch);
    if (bad(b)) return b;
    return ok(`${owner}:${branch}`);
  }

  async #fetchPull(repoP: string, number: number, o?: CallOptions): AsyncResult<HostedPullRequest> {
    return this.#one(
      { method: 'GET', path: `/repos/${repoP}/pulls/${number}`, what: 'reading a pull request' },
      (x) => mapPr(x, this.#host),
      o,
    );
  }

  async #getPull(
    repo: HostedRepoId,
    number: number,
    o?: CallOptions,
  ): AsyncResult<HostedPullRequest> {
    const p = repoPath(repo);
    if (bad(p)) return p;
    const n = checkNumber(number);
    if (bad(n)) return n;
    const raw = await this.#client.call(
      { method: 'GET', path: `/repos/${p.value}/pulls/${number}`, what: 'reading a pull request' },
      o,
    );
    if (bad(raw)) return raw;
    const json = this.#client.json(raw.value, 'reading a pull request');
    if (bad(json)) return json;
    const first = mapPr(json.value, this.#host);
    if (bad(first)) return first;
    const extra = await this.#graphqlPullInfo(repo, number, o);
    if (bad(extra)) return extra;
    const merged = mapPr(json.value, this.#host, extra.value.reviewState);
    if (bad(merged)) return merged;
    return ok(
      merged.value.mergeable === null && extra.value.mergeable !== null
        ? { ...merged.value, mergeable: extra.value.mergeable }
        : merged.value,
    );
  }

  /** Review decision and mergeability from GraphQL; best effort (anonymous or failing: none). */
  async #graphqlPullInfo(
    repo: HostedRepoId,
    number: number,
    o?: CallOptions,
  ): AsyncResult<{ reviewState: HostedPullRequest['reviewState']; mergeable: boolean | null }> {
    const none = { reviewState: 'none' as const, mergeable: null };
    const url = this.#client.graphqlUrl();
    if (bad(url)) return ok(none);
    const reply = await this.#client.call(
      {
        method: 'POST',
        url: url.value,
        idempotent: true,
        requireAuth: true,
        what: 'reading review state',
        body: {
          query:
            'query($o:String!,$n:String!,$num:Int!){repository(owner:$o,name:$n){pullRequest(number:$num){reviewDecision mergeable}}}',
          variables: { o: repo.owner, n: repo.name, num: number },
        },
      },
      o,
    );
    if (bad(reply)) {
      const c = reply.error.code;
      if (c === 'Cancelled' || c === 'Timeout') return reply;
      this.#ctx.logger.debug('github.graphql.skipped', { code: c });
      return ok(none);
    }
    const json = this.#client.json(reply.value, 'reading review state');
    const pr = json.ok
      ? rec(rec(rec(rec(json.value)?.['data'])?.['repository'])?.['pullRequest'])
      : undefined;
    if (pr === undefined) return ok(none);
    const m = pr['mergeable'];
    return ok({
      reviewState: reviewStateOf(pr['reviewDecision']),
      mergeable: m === 'MERGEABLE' ? true : m === 'CONFLICTING' ? false : null,
    });
  }

  async #createPull(
    repo: HostedRepoId,
    spec: HostedPrSpec,
    o?: CallOptions,
  ): AsyncResult<HostedPullRequest> {
    const what = 'creating a pull request';
    const p = repoPath(repo);
    if (bad(p)) return p;
    if (spec.title.trim() === '') return err(invalid('pr.title', 'A pull request needs a title.'));
    for (const r of [spec.head.branch, spec.base]) {
      const c = checkRef(r);
      if (bad(c)) return c;
    }
    for (const l of [...spec.reviewers, ...spec.assignees]) {
      const c = checkLogin(l, 'user');
      if (bad(c)) return c;
    }
    let head = spec.head.branch;
    let headRepo: string | undefined;
    const hr = spec.head.repo;
    if (hr !== undefined) {
      const hp = repoPath(hr);
      if (bad(hp)) return hp;
      if (hr.owner.toLowerCase() !== repo.owner.toLowerCase()) head = `${hr.owner}:${head}`;
      if (hr.name.toLowerCase() !== repo.name.toLowerCase() || head.includes(':'))
        headRepo = `${hr.owner}/${hr.name}`;
      if (
        hr.owner.toLowerCase() === repo.owner.toLowerCase() &&
        hr.name.toLowerCase() === repo.name.toLowerCase()
      )
        headRepo = undefined;
    }
    const created = await this.#client.call(
      {
        method: 'POST',
        path: `/repos/${p.value}/pulls`,
        what,
        requireAuth: true,
        body: {
          title: spec.title,
          body: spec.body,
          head,
          ...(headRepo === undefined ? {} : { head_repo: headRepo }),
          base: spec.base,
          draft: spec.draft,
          maintainer_can_modify: true,
        },
        mapError: (res, msg) => {
          if (res.status !== 422) return undefined;
          const text = failText(msg);
          if (/already exists/i.test(text)) return precondition('alreadyExists', what, msg, 422);
          if (/draft/i.test(text)) return precondition('draft', what, msg, 422);
          return undefined;
        },
      },
      o,
    );
    if (bad(created)) return created;
    const json = this.#client.json(created.value, what);
    if (bad(json)) return json;
    const pr = mapPr(json.value, this.#host);
    if (bad(pr)) return pr;
    const number = pr.value.number;

    // Follow-ups are best effort: the pull request exists now, so a failure here must not hide it
    // (nor is closing it a sane rollback). Failures are logged; the returned record is re-read.
    let touched = false;
    if (spec.reviewers.length > 0) {
      const r = await this.#client.call(
        {
          method: 'POST',
          path: `/repos/${p.value}/pulls/${number}/requested_reviewers`,
          body: { reviewers: spec.reviewers },
          what: 'requesting reviewers',
          requireAuth: true,
        },
        o,
      );
      touched = true;
      if (bad(r)) {
        if (isAbort(r.error)) return r;
        this.#ctx.logger.warn('github.pr.reviewersFailed', { number, code: r.error.code });
      }
    }
    if (spec.labels.length > 0 || spec.assignees.length > 0) {
      const r = await this.#client.call(
        {
          method: 'PATCH',
          path: `/repos/${p.value}/issues/${number}`,
          body: {
            ...(spec.labels.length > 0 ? { labels: spec.labels } : {}),
            ...(spec.assignees.length > 0 ? { assignees: spec.assignees } : {}),
          },
          what: 'labelling a pull request',
          requireAuth: true,
        },
        o,
      );
      touched = true;
      if (bad(r)) {
        if (isAbort(r.error)) return r;
        this.#ctx.logger.warn('github.pr.metadataFailed', { number, code: r.error.code });
      }
    }
    if (!touched) return pr;
    const again = await this.#fetchPull(p.value, number, o);
    if (bad(again) && isAbort(again.error)) return again;
    return again.ok ? again : pr;
  }

  async #mergePull(
    repo: HostedRepoId,
    number: number,
    spec: HostedMergeSpec,
    o?: CallOptions,
  ): AsyncResult<HostedMergeResult> {
    const what = 'merging a pull request';
    const p = repoPath(repo);
    if (bad(p)) return p;
    const n = checkNumber(number);
    if (bad(n)) return n;
    const reply = await this.#client.call(
      {
        method: 'PUT',
        path: `/repos/${p.value}/pulls/${number}/merge`,
        what,
        requireAuth: true,
        body: {
          merge_method: spec.method,
          ...(spec.expectedHeadSha === undefined ? {} : { sha: spec.expectedHeadSha }),
          ...(spec.title === undefined ? {} : { commit_title: spec.title }),
          ...(spec.message === undefined ? {} : { commit_message: spec.message }),
        },
        mapError: (res, msg) => {
          if (res.status === 405) return precondition('notMergeable', what, msg, 405);
          if (res.status === 409) return precondition('headChanged', what, msg, 409);
          return undefined;
        },
      },
      o,
    );
    if (bad(reply)) return reply;
    const json = this.#client.json(reply.value, what);
    if (bad(json)) return json;
    const body = rec(json.value);
    const merged = body?.['merged'] === true;
    const sha = typeof body?.['sha'] === 'string' && merged ? body['sha'] : null;
    if (merged && spec.deleteBranch === true) await this.#deleteHeadBranch(p.value, number, o);
    return ok({ merged, sha });
  }

  /** Best effort: the merge already happened. */
  async #deleteHeadBranch(repoP: string, number: number, o?: CallOptions): Promise<void> {
    const pr = await this.#fetchPull(repoP, number, o);
    if (bad(pr)) return;
    const { head, base } = pr.value;
    if (head.repo === null) return;
    const sameRepo =
      base.repo !== null &&
      head.repo.owner.toLowerCase() === base.repo.owner.toLowerCase() &&
      head.repo.name.toLowerCase() === base.repo.name.toLowerCase();
    if (sameRepo && head.ref === base.ref) return;
    const hp = repoPath(head.repo);
    if (bad(hp)) return;
    const r = await this.#client.call(
      {
        method: 'DELETE',
        path: `/repos/${hp.value}/git/refs/heads/${encodePath(head.ref)}`,
        what: 'deleting the merged branch',
        requireAuth: true,
      },
      o,
    );
    if (bad(r))
      this.#ctx.logger.warn('github.pr.deleteBranchFailed', { number, code: r.error.code });
  }

  async #review(
    repo: HostedRepoId,
    number: number,
    spec: HostedReviewSpec,
    o?: CallOptions,
  ): AsyncResult<HostedReview> {
    const what = 'submitting a review';
    const p = repoPath(repo);
    if (bad(p)) return p;
    const n = checkNumber(number);
    if (bad(n)) return n;
    if (spec.event !== 'approve' && spec.body.trim() === '' && spec.comments.length === 0)
      return err(invalid('review.body', 'This review needs a comment.'));
    const comments = spec.comments.map((c) => ({
      path: c.path,
      line: c.line,
      side: c.side === 'left' ? 'LEFT' : 'RIGHT',
      body: c.suggestion === undefined ? c.body : `${c.body}\n\n${suggestionBlock(c.suggestion)}`,
    }));
    const reply = await this.#client.call(
      {
        method: 'POST',
        path: `/repos/${p.value}/pulls/${number}/reviews`,
        what,
        requireAuth: true,
        body: { event: reviewEvents[spec.event], body: spec.body, comments },
      },
      o,
    );
    if (bad(reply)) return reply;
    const json = this.#client.json(reply.value, what);
    if (bad(json)) return json;
    const r = rec(json.value);
    const id = r?.['id'];
    if (typeof id !== 'number' && typeof id !== 'string')
      return err(badPayload(what, 'missing "id"'));
    const url = r?.['html_url'];
    return ok({ id: String(id), state: spec.event, webUrl: typeof url === 'string' ? url : null });
  }

  async #diff(repo: HostedRepoId, number: number, o?: CallOptions): AsyncResult<string> {
    const what = 'reading a pull request diff';
    const p = repoPath(repo);
    if (bad(p)) return p;
    const n = checkNumber(number);
    if (bad(n)) return n;
    const reply = await this.#client.call(
      {
        method: 'GET',
        path: `/repos/${p.value}/pulls/${number}`,
        accept: 'application/vnd.github.v3.diff',
        what,
        mapError: (res, msg) =>
          res.status === 406 || (res.status === 422 && /too large|exceeded/i.test(failText(msg)))
            ? precondition('diffTooLarge', what, msg, res.status)
            : undefined,
      },
      o,
    );
    if (bad(reply)) return reply;
    return ok(textOf(reply.value.body));
  }

  // ---- issues --------------------------------------------------------------------------

  readonly issues = {
    list: (repo: HostedRepoId, query: HostedIssueQuery, o?: CallOptions) =>
      this.#listIssues(repo, query, o),
    get: (repo: HostedRepoId, number: number, o?: CallOptions) => this.#getIssue(repo, number, o),
    create: (repo: HostedRepoId, spec: HostedIssueSpec, o?: CallOptions) =>
      this.#createIssue(repo, spec, o),
    update: (repo: HostedRepoId, number: number, patch: HostedIssuePatch, o?: CallOptions) =>
      this.#updateIssue(repo, number, patch, o),
  };

  async #listIssues(
    repo: HostedRepoId,
    query: HostedIssueQuery,
    o?: CallOptions,
  ): AsyncResult<HostedPage<HostedIssue>> {
    const what = 'listing issues';
    const p = repoPath(repo);
    if (bad(p)) return p;
    const state = query.state ?? 'open';
    for (const [v, w] of [
      [query.assignee, 'assignee'],
      [query.author, 'author'],
    ] as const) {
      if (v !== undefined) {
        const c = checkLogin(v, w);
        if (bad(c)) return c;
      }
    }
    const labels = query.labels ?? [];
    for (const l of labels)
      if (l.trim() === '' || /[,\r\n"]/.test(l))
        return err(invalid('issue.label', 'Invalid label: {label}', { label: l }));
    const search = query.search === undefined ? '' : searchText(query.search);
    const map = (x: unknown): Result<HostedIssue> => mapIssue(x);
    if (search !== '') {
      const q = [
        `repo:${repo.owner}/${repo.name}`,
        'is:issue',
        state === 'all' ? '' : `is:${state}`,
        query.assignee === undefined ? '' : `assignee:${query.assignee}`,
        query.author === undefined ? '' : `author:${query.author}`,
        ...labels.map((l) => `label:${quote(l)}`),
        search,
      ]
        .filter((s) => s !== '')
        .join(' ');
      return this.#list(
        '/search/issues',
        { q, sort: 'created', order: 'desc' },
        query,
        what,
        map,
        o,
        {
          extract: (j) => asArray(rec(j)?.['items']),
        },
      );
    }
    return this.#list(
      `/repos/${p.value}/issues`,
      {
        state,
        sort: 'created',
        direction: 'desc',
        ...(query.assignee === undefined ? {} : { assignee: query.assignee }),
        ...(query.author === undefined ? {} : { creator: query.author }),
        ...(labels.length === 0 ? {} : { labels: labels.join(',') }),
      },
      query,
      what,
      map,
      o,
      // The issues endpoint also lists pull requests; they are not issues here.
      { extract: (j) => asArray(j)?.filter((x) => !isPullRequestEntry(x)) },
    );
  }

  async #getIssue(repo: HostedRepoId, number: number, o?: CallOptions): AsyncResult<HostedIssue> {
    const p = repoPath(repo);
    if (bad(p)) return p;
    const n = checkNumber(number);
    if (bad(n)) return n;
    return this.#issueCall(
      { method: 'GET', path: `/repos/${p.value}/issues/${number}`, what: 'reading an issue' },
      o,
    );
  }

  /** One issue payload; a pull request number is not an issue (`NotFound`). */
  async #issueCall(
    req: Parameters<GithubClient['call']>[0],
    o?: CallOptions,
  ): AsyncResult<HostedIssue> {
    const reply = await this.#client.call(req, o);
    if (bad(reply)) return reply;
    const json = this.#client.json(reply.value, req.what);
    if (bad(json)) return json;
    if (isPullRequestEntry(json.value))
      return err(
        AppError.create({
          code: 'NotFound',
          message: {
            key: 'github.issue.isPullRequest',
            fallback: 'That number is a pull request, not an issue.',
          },
        }),
      );
    return mapIssue(json.value);
  }

  async #createIssue(
    repo: HostedRepoId,
    spec: HostedIssueSpec,
    o?: CallOptions,
  ): AsyncResult<HostedIssue> {
    const p = repoPath(repo);
    if (bad(p)) return p;
    if (spec.title.trim() === '') return err(invalid('issue.title', 'An issue needs a title.'));
    for (const a of spec.assignees) {
      const c = checkLogin(a, 'assignee');
      if (bad(c)) return c;
    }
    return this.#issueCall(
      {
        method: 'POST',
        path: `/repos/${p.value}/issues`,
        what: 'creating an issue',
        requireAuth: true,
        body: {
          title: spec.title,
          body: spec.body,
          labels: spec.labels,
          assignees: spec.assignees,
        },
      },
      o,
    );
  }

  async #updateIssue(
    repo: HostedRepoId,
    number: number,
    patch: HostedIssuePatch,
    o?: CallOptions,
  ): AsyncResult<HostedIssue> {
    const p = repoPath(repo);
    if (bad(p)) return p;
    const n = checkNumber(number);
    if (bad(n)) return n;
    if (patch.title?.trim() === '') return err(invalid('issue.title', 'An issue needs a title.'));
    for (const a of patch.assignees ?? []) {
      const c = checkLogin(a, 'assignee');
      if (bad(c)) return c;
    }
    const body = {
      ...(patch.title === undefined ? {} : { title: patch.title }),
      ...(patch.body === undefined ? {} : { body: patch.body }),
      ...(patch.state === undefined ? {} : { state: patch.state }),
      ...(patch.labels === undefined ? {} : { labels: patch.labels }),
      ...(patch.assignees === undefined ? {} : { assignees: patch.assignees }),
    };
    if (Object.keys(body).length === 0) return this.#getIssue(repo, number, o);
    return this.#issueCall(
      {
        method: 'PATCH',
        path: `/repos/${p.value}/issues/${number}`,
        what: 'updating an issue',
        requireAuth: true,
        body,
      },
      o,
    );
  }

  // ---- CI, templates, keys -------------------------------------------------------------

  async ciStatus(repo: HostedRepoId, ref: string, o?: CallOptions): AsyncResult<HostedCiStatus> {
    const what = 'reading CI status';
    const p = repoPath(repo);
    if (bad(p)) return p;
    const r = checkRef(ref);
    if (bad(r)) return r;
    const enc = encodePath(ref);
    const status = await this.#client.call(
      {
        method: 'GET',
        path: `/repos/${p.value}/commits/${enc}/status`,
        query: { per_page: 100 },
        what,
      },
      o,
    );
    if (bad(status)) return status;
    const sj = this.#client.json(status.value, what);
    if (bad(sj)) return sj;
    const checks = mapStatuses(sj.value);
    const sha = rec(sj.value)?.['sha'];
    if (typeof sha !== 'string') return err(badPayload(what, 'missing "sha"'));

    for (let page = 1; page <= maxCheckPages; page++) {
      const runs = await this.#client.call(
        {
          method: 'GET',
          path: `/repos/${p.value}/commits/${enc}/check-runs`,
          query: { per_page: 100, page },
          what,
        },
        o,
      );
      if (bad(runs)) {
        const code = runs.error.code;
        // Tokens without the checks scope or GitHub Apps only setups: statuses alone are fine.
        if (code === 'NotFound' || code === 'AuthFailed') break;
        return runs;
      }
      const rj = this.#client.json(runs.value, what);
      if (bad(rj)) return rj;
      checks.push(...mapCheckRuns(rj.value));
      if (runs.value.nextPage === null) break;
    }
    const web = this.#client.endpoints.ok ? this.#client.endpoints.value.web : null;
    const url = web === null ? null : `${web}/${repo.owner}/${repo.name}/commit/${sha}/checks`;
    return ok(buildCiStatus(sha, checks, url));
  }

  async templates(repo: HostedRepoId, o?: CallOptions): AsyncResult<readonly HostedPrTemplate[]> {
    const what = 'reading pull request templates';
    const p = repoPath(repo);
    if (bad(p)) return p;
    const out: HostedPrTemplate[] = [];
    let haveDefault = false;
    const listing = async (dir: string): AsyncResult<readonly unknown[]> => {
      const r = await this.#client.call(
        {
          method: 'GET',
          path: `/repos/${p.value}/contents${dir === '' ? '' : `/${encodePath(dir)}`}`,
          what,
          // An empty repository answers 404 or 409; both mean "no templates".
          mapError: (res) =>
            res.status === 409
              ? AppError.create({
                  code: 'NotFound',
                  message: { key: 'github.empty', fallback: 'Empty repository.' },
                })
              : undefined,
        },
        o,
      );
      if (bad(r)) return r;
      const j = this.#client.json(r.value, what);
      if (bad(j)) return j;
      return ok(asArray(j.value) ?? []);
    };
    const fetchFile = async (path: string): AsyncResult<string> => {
      const r = await this.#client.call(
        {
          method: 'GET',
          path: `/repos/${p.value}/contents/${encodePath(path)}`,
          accept: 'application/vnd.github.raw+json',
          what,
          maxResponseBytes: 1024 * 1024,
        },
        o,
      );
      return r.ok ? ok(textOf(r.value.body)) : r;
    };
    for (const dir of ['.github', '', 'docs']) {
      const entries = await listing(dir);
      if (bad(entries)) {
        if (entries.error.code === 'NotFound') continue;
        return entries;
      }
      for (const e of entries.value) {
        const entry = rec(e);
        const name = entry?.['name'];
        const path = entry?.['path'];
        const type = entry?.['type'];
        if (typeof name !== 'string' || typeof path !== 'string') continue;
        if (type === 'file' && /^pull_request_template\.md$/i.test(name) && !haveDefault) {
          const body = await fetchFile(path);
          if (bad(body)) return body;
          out.push({ name: 'default', body: body.value });
          haveDefault = true;
        } else if (type === 'dir' && /^pull_request_template$/i.test(name)) {
          const files = await listing(path);
          if (bad(files)) {
            if (files.error.code === 'NotFound') continue;
            return files;
          }
          for (const f of files.value) {
            const fe = rec(f);
            const fname = fe?.['name'];
            const fpath = fe?.['path'];
            if (
              typeof fname !== 'string' ||
              typeof fpath !== 'string' ||
              fe?.['type'] !== 'file' ||
              !/\.(md|markdown|txt)$/i.test(fname) ||
              out.length >= maxTemplates
            )
              continue;
            const body = await fetchFile(fpath);
            if (bad(body)) return body;
            out.push({ name: fname, body: body.value });
          }
        }
      }
    }
    return ok(out);
  }

  async uploadSshKey(title: string, publicKey: string, o?: CallOptions): AsyncResult<HostedSshKey> {
    const what = 'uploading an SSH key';
    const key = publicKey.trim();
    if (!sshKeyPattern.test(key))
      return err(invalid('ssh.key', 'The SSH public key is not a single OpenSSH public key line.'));
    if (title.trim() === '' || /[\r\n]/.test(title))
      return err(invalid('ssh.title', 'Invalid SSH key title.'));
    const reply = await this.#client.call(
      {
        method: 'POST',
        path: '/user/keys',
        what,
        requireAuth: true,
        body: { title, key },
        mapError: (res, msg) =>
          res.status === 422 && /already in use|already exists/i.test(failText(msg))
            ? precondition('alreadyExists', what, msg, 422)
            : undefined,
      },
      o,
    );
    if (bad(reply)) return reply;
    const json = this.#client.json(reply.value, what);
    if (bad(json)) return json;
    const r = rec(json.value);
    const id = r?.['id'];
    if (typeof id !== 'number' && typeof id !== 'string')
      return err(badPayload(what, 'missing "id"'));
    return ok({ id: String(id), title: typeof r?.['title'] === 'string' ? r['title'] : title });
  }

  // ---- plumbing ------------------------------------------------------------------------

  async #one<T>(
    req: Parameters<GithubClient['call']>[0],
    map: (json: unknown) => Result<T>,
    o?: CallOptions,
  ): AsyncResult<T> {
    const reply = await this.#client.call(req, o);
    if (bad(reply)) return reply;
    const json = this.#client.json(reply.value, req.what);
    if (bad(json)) return json;
    return map(json.value);
  }

  async #list<T>(
    path: string,
    query: Readonly<Record<string, string | number | undefined>>,
    page: HostedPageQuery,
    what: string,
    map: (x: unknown) => Result<T>,
    o?: CallOptions,
    opts: ListOptions<T> = {},
  ): AsyncResult<HostedPage<T>> {
    const cursor = parseCursor(page.cursor);
    if (bad(cursor)) return cursor;
    const reply = await this.#client.call(
      {
        method: 'GET',
        path,
        what,
        query: { ...query, per_page: clampPerPage(page.perPage), page: cursor.value },
        ...(opts.mapError === undefined ? {} : { mapError: opts.mapError }),
      },
      o,
    );
    if (bad(reply)) return reply;
    const json = this.#client.json(reply.value, what);
    if (bad(json)) return json;
    const raw = (opts.extract ?? asArray)(json.value);
    if (raw === undefined) return err(badPayload(what, 'expected a list'));
    const items: T[] = [];
    for (const x of raw) {
      const m = map(x);
      if (bad(m)) return m;
      if (opts.keep === undefined || opts.keep(m.value, x)) items.push(m.value);
    }
    return ok({
      items,
      nextCursor: reply.value.nextPage === null ? null : String(reply.value.nextPage),
    });
  }

  /** Maps `items` with bounded concurrency; the first error wins, order is kept. */
  async #pool<A, B>(items: readonly A[], fn: (a: A) => AsyncResult<B>): AsyncResult<B[]> {
    const results: (B | undefined)[] = new Array<B | undefined>(items.length).fill(undefined);
    let next = 0;
    let failure: AppError | undefined;
    const worker = async (): Promise<void> => {
      while (failure === undefined) {
        const i = next++;
        if (i >= items.length) return;
        // i < items.length was checked just above.
        const r = await fn(items[i] as A);
        if (!r.ok) failure ??= r.error;
        else results[i] = r.value;
      }
    };
    await Promise.all(Array.from({ length: Math.min(searchConcurrency, items.length) }, worker));
    // Every slot was filled when no worker failed.
    return failure === undefined ? ok(results as B[]) : err(failure);
  }
}

function asArray(x: unknown): readonly unknown[] | undefined {
  // Array.isArray narrowed to any[].
  return Array.isArray(x) ? (x as unknown[]) : undefined;
}

function isAbort(e: AppError): boolean {
  return e.code === 'Cancelled' || e.code === 'Timeout';
}

/** A Markdown suggestion block whose fence is longer than any backtick run inside. */
export function suggestionBlock(text: string): string {
  let longest = 0;
  for (const m of text.matchAll(/`+/g)) longest = Math.max(longest, m[0].length);
  const fence = '`'.repeat(Math.max(3, longest + 1));
  return `${fence}suggestion\n${text}\n${fence}`;
}
