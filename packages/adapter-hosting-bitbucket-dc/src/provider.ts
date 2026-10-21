/** The `HostingProviderPort` for Bitbucket Data Center / Server (REST 1.0). */
import {
  AppError,
  err,
  ok,
  type AsyncResult,
  type CallOptions,
  type Result,
} from '@git-averse/kernel';

import { DcClient, type RetryOptions } from './client.js';
import {
  buildCiStatus,
  mapCiCheck,
  mapPullRequest,
  mapRepo,
  mapUser,
  mergeableOf,
  type DcUser,
  type MapContext,
} from './mappers.js';
import type {
  HostedCiCheck,
  HostedCiStatus,
  HostedForkSpec,
  HostedIssue,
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
} from './ports.js';
import { repoPath, sameServerHost, validSegment } from './urls.js';
import {
  abortedResult,
  asRec,
  dcFail,
  guard,
  hasControlChar,
  MalformedResponse,
  optBool,
  optNum,
  optStr,
  reqArr,
  reqRec,
  reqStr,
  truncate,
  unsupported,
  type Rec,
} from './util.js';

/** Provider id of this adapter. */
export const providerId = 'bitbucketDc';

const defaultPerPage = 25;
const maxPerPage = 100;
const maxDiffBytes = 64 * 1024 * 1024;
const maxTemplateBytes = 256 * 1024;
const meTtlMs = 60_000;
const maxCiPages = 5;
const fullSha = /^(?:[0-9a-f]{40}|[0-9a-f]{64})$/i;
const sshKeyFormat =
  /^(?:ssh-[a-z0-9]+|ecdsa-sha2-nistp\d+|sk-[a-z0-9@.-]+) [A-Za-z0-9+/]+={0,3}(?: [^\r\n]*)?$/;
const templatePaths: readonly { readonly path: string; readonly name: string }[] = [
  { path: 'pull_request_template.md', name: 'default' },
  { path: '.bitbucket/pull_request_template.md', name: '.bitbucket/pull_request_template.md' },
  { path: '.github/pull_request_template.md', name: '.github/pull_request_template.md' },
  { path: 'docs/pull_request_template.md', name: 'docs/pull_request_template.md' },
];

/** The same error marked partial, with how many comments were posted and rolled back. */
function withPosted(e: AppError, posted: number, rolledBack: number): Result<never> {
  return err(
    AppError.create({
      code: e.code,
      message: e.message,
      retryable: e.retryable,
      details: {
        ...e.details,
        partial: posted > 0,
        postedComments: posted,
        rolledBackComments: rolledBack,
      },
      cause: e,
    }),
  );
}

/** Deadline of each rollback request (they run without the caller's signal). */
const rollbackTimeoutMs = 10_000;

function clampPerPage(n: number | undefined): number {
  if (n === undefined || !Number.isFinite(n)) return defaultPerPage;
  return Math.min(maxPerPage, Math.max(1, Math.floor(n)));
}

/** A cursor is the numeric `start` offset the server handed out; anything else is refused. */
function cursorStart(cursor: string | undefined): Result<number | undefined> {
  if (cursor === undefined) return ok(undefined);
  if (!/^\d{1,9}$/.test(cursor)) {
    return dcFail('InvalidArgument', 'cursor', 'The page cursor is not valid.');
  }
  return ok(Number(cursor));
}

function validNumber(n: number): Result<number> {
  return Number.isSafeInteger(n) && n > 0
    ? ok(n)
    : dcFail('InvalidArgument', 'number', 'The pull request number must be a positive integer.');
}

function validRefName(name: string, what: string): Result<string> {
  const t = name.trim();
  if (t.length === 0 || t.length > 1024 || hasControlChar(t) || t.startsWith('-')) {
    return dcFail('InvalidArgument', 'ref', `The ${what} is not a valid branch name.`);
  }
  return ok(t);
}

const fullRef = (branch: string): string =>
  branch.startsWith('refs/') ? branch : `refs/heads/${branch}`;

interface Me extends DcUser {
  readonly token: string | null;
  readonly at: number;
}

/** One connection to a Data Center server. */
export class BitbucketDcProvider implements HostingProviderPort {
  readonly id = providerId;
  readonly #ctx: ProviderContext;
  readonly #client: DcClient;
  #me: Me | undefined;

  constructor(ctx: ProviderContext, retry: Partial<RetryOptions> = {}) {
    this.#ctx = ctx;
    this.#client = new DcClient(ctx, retry);
  }

  matches(host: string): boolean {
    return sameServerHost(host, this.#ctx.host);
  }

  #mapCtx(): Result<MapContext> {
    const root = this.#client.root();
    return root.ok ? ok({ host: this.#ctx.host, root: root.value }) : root;
  }

  /** Account of the token via the application-links "whoami" servlet, then its user record. */
  async #whoami(o?: CallOptions): AsyncResult<DcUser> {
    const aborted = abortedResult(o?.signal);
    if (aborted !== undefined) return aborted;
    const mc = this.#mapCtx();
    if (!mc.ok) return mc;
    const token = await this.#ctx.token(o);
    if (!token.ok) return token;
    const tokenText: string | null = token.value;
    const cached = this.#me;
    if (cached?.token === tokenText && this.#ctx.clock.monotonic() - cached.at < meTtlMs) {
      return ok(cached);
    }
    if (tokenText === null) {
      return dcFail('AuthFailed', 'anonymous', 'Not signed in to Bitbucket (no access token).');
    }
    const res = await this.#client.send(
      {
        method: 'GET',
        family: 'root',
        path: '/plugins/servlet/applinks/whoami',
        accept: 'text',
        maxResponseBytes: 4096,
      },
      o,
    );
    if (!res.ok) return res;
    const header = res.value.headers['x-ausername'];
    let name = header ?? res.value.text.trim();
    try {
      name = decodeURIComponent(name);
    } catch (e: unknown) {
      if (!(e instanceof URIError)) throw e;
    }
    if (name === '' || !validSegment(name) || /\s/.test(name) || name.startsWith('<')) {
      return dcFail('AuthFailed', 'whoami', 'Bitbucket did not recognise the access token.');
    }
    let user: DcUser = { login: name, slug: name.toLowerCase() };
    const detail = await this.#client.json(
      { method: 'GET', path: `/users/${encodeURIComponent(name)}` },
      o,
    );
    if (detail.ok) {
      const mapped = guard('user', () => mapUser(detail.value, mc.value));
      if (mapped.ok) user = mapped.value;
    } else if (detail.error.code === 'Cancelled' || detail.error.code === 'Timeout') {
      return detail;
    }
    this.#me = { ...user, token: tokenText, at: this.#ctx.clock.monotonic() };
    return ok(user);
  }

  async currentUser(o?: CallOptions): AsyncResult<HostedUser> {
    const me = await this.#whoami(o);
    if (!me.ok) return me;
    return ok({
      login: me.value.login,
      ...(me.value.name === undefined ? {} : { name: me.value.name }),
      ...(me.value.avatarUrl === undefined ? {} : { avatarUrl: me.value.avatarUrl }),
    });
  }

  /** GET of a paginated `values` listing mapped item by item. */
  async #list<T>(
    path: string,
    query: Record<string, string | number | undefined>,
    page: HostedPageQuery,
    what: string,
    map: (raw: unknown, mc: MapContext) => T,
    o?: CallOptions,
  ): AsyncResult<HostedPage<T>> {
    const mc = this.#mapCtx();
    if (!mc.ok) return mc;
    const start = cursorStart(page.cursor);
    if (!start.ok) return start;
    const res = await this.#client.json(
      {
        method: 'GET',
        path,
        query: { ...query, limit: clampPerPage(page.perPage), start: start.value },
      },
      o,
    );
    if (!res.ok) return res;
    return guard(what, () => {
      const body = reqRec(res.value, what);
      const values = reqArr(body['values'], `${what}.values`);
      const next = optNum(body, 'nextPageStart');
      const last = optBool(body, 'isLastPage') !== false;
      return {
        items: values.map((v) => map(v, mc.value)),
        nextCursor: !last && next !== undefined && next >= 0 ? String(Math.floor(next)) : null,
      };
    });
  }

  async repos(query: HostedRepoQuery, o?: CallOptions): AsyncResult<HostedPage<HostedRepo>> {
    const early = abortedResult(o?.signal);
    if (early !== undefined) return early;
    let owner = query.owner;
    if (owner === undefined && query.affiliation === 'mine') {
      const me = await this.#whoami(o);
      if (!me.ok) return me;
      owner = `~${me.value.login}`;
    }
    const search = query.search?.trim();
    if (owner !== undefined) {
      if (!validSegment(owner))
        return dcFail('InvalidArgument', 'owner', 'The project key is not valid.');
      const page = await this.#list(
        `/projects/${encodeURIComponent(owner)}/repos`,
        {},
        query,
        'repository list',
        mapRepo,
        o,
      );
      if (!page.ok || search === undefined || search === '') return page;
      // The project listing has no name filter; narrow the page here.
      const needle = search.toLowerCase();
      return ok({
        ...page.value,
        items: page.value.items.filter((r) => r.id.name.toLowerCase().includes(needle)),
      });
    }
    return this.#list(
      '/repos',
      { name: search === '' ? undefined : search },
      query,
      'repository list',
      mapRepo,
      o,
    );
  }

  async #defaultBranch(path: string, o?: CallOptions): AsyncResult<string | null> {
    const res = await this.#client.json({ method: 'GET', path: `${path}/branches/default` }, o);
    if (!res.ok) {
      const c = res.error.code;
      // A repository without commits has no default branch (404); other errors are not fatal here.
      return c === 'Cancelled' || c === 'Timeout' || c === 'AuthFailed' ? res : ok(null);
    }
    return ok(optStr(asRec(res.value), 'displayId') ?? null);
  }

  async repo(id: HostedRepoId, o?: CallOptions): AsyncResult<HostedRepo> {
    const early = abortedResult(o?.signal);
    if (early !== undefined) return early;
    const path = repoPath(id);
    if (!path.ok) return path;
    const mc = this.#mapCtx();
    if (!mc.ok) return mc;
    const res = await this.#client.json({ method: 'GET', path: path.value }, o);
    if (!res.ok) return res;
    const repo = guard('repository', () => mapRepo(res.value, mc.value));
    if (!repo.ok) return repo;
    const branch = await this.#defaultBranch(path.value, o);
    if (!branch.ok) return branch;
    return ok({ ...repo.value, defaultBranch: branch.value });
  }

  readonly forks = {
    list: async (
      repo: HostedRepoId,
      page: HostedPageQuery = {},
      o?: CallOptions,
    ): AsyncResult<HostedPage<HostedRepo>> => {
      const early = abortedResult(o?.signal);
      if (early !== undefined) return early;
      const path = repoPath(repo);
      if (!path.ok) return path;
      return this.#list(`${path.value}/forks`, {}, page, 'fork list', mapRepo, o);
    },
    create: async (
      repo: HostedRepoId,
      spec: HostedForkSpec,
      o?: CallOptions,
    ): AsyncResult<HostedRepo> => {
      const early = abortedResult(o?.signal);
      if (early !== undefined) return early;
      const path = repoPath(repo);
      if (!path.ok) return path;
      const mc = this.#mapCtx();
      if (!mc.ok) return mc;
      let project = spec.owner;
      if (project === undefined) {
        const me = await this.#whoami(o);
        if (!me.ok) return me;
        project = `~${me.value.login}`;
      }
      if (!validSegment(project))
        return dcFail('InvalidArgument', 'owner', 'The project key is not valid.');
      const name = spec.name?.trim();
      if (name !== undefined && (name === '' || hasControlChar(name) || name.length > 128)) {
        return dcFail('InvalidArgument', 'name', 'The fork name is not valid.');
      }
      const res = await this.#client.json(
        {
          method: 'POST',
          path: path.value,
          body: { ...(name === undefined ? {} : { name }), project: { key: project } },
        },
        o,
      );
      if (!res.ok) return res;
      return guard('repository', () => mapRepo(res.value, mc.value));
    },
  };

  async createRepo(spec: HostedRepoSpec, o?: CallOptions): AsyncResult<HostedRepo> {
    const early = abortedResult(o?.signal);
    if (early !== undefined) return early;
    const name = spec.name.trim();
    if (name === '' || name.length > 128 || hasControlChar(name)) {
      return dcFail('InvalidArgument', 'name', 'The repository name is not valid.');
    }
    if (spec.initialize === true) {
      return unsupported(
        'initializeRepository',
        'Bitbucket Data Center cannot create an initial commit through its REST API.',
      );
    }
    const mc = this.#mapCtx();
    if (!mc.ok) return mc;
    let project = spec.owner;
    if (project === undefined) {
      const me = await this.#whoami(o);
      if (!me.ok) return me;
      project = `~${me.value.login}`;
    }
    if (!validSegment(project))
      return dcFail('InvalidArgument', 'owner', 'The project key is not valid.');
    const description = spec.description?.trim();
    const res = await this.#client.json(
      {
        method: 'POST',
        path: `/projects/${encodeURIComponent(project)}/repos`,
        body: {
          name,
          scmId: 'git',
          forkable: true,
          public: !spec.private,
          ...(description === undefined || description === '' ? {} : { description }),
        },
      },
      o,
    );
    if (!res.ok) return res;
    return guard('repository', () => mapRepo(res.value, mc.value));
  }

  async #getPr(
    repo: HostedRepoId,
    number: number,
    o?: CallOptions,
  ): AsyncResult<{ pr: HostedPullRequest; raw: Rec }> {
    const path = repoPath(repo);
    if (!path.ok) return path;
    const n = validNumber(number);
    if (!n.ok) return n;
    const mc = this.#mapCtx();
    if (!mc.ok) return mc;
    const res = await this.#client.json(
      { method: 'GET', path: `${path.value}/pull-requests/${n.value}` },
      o,
    );
    if (!res.ok) return res;
    return guard('pull request', () => ({
      pr: mapPullRequest(res.value, mc.value),
      raw: reqRec(res.value, 'pullRequest'),
    }));
  }

  readonly pullRequests = {
    list: async (
      repo: HostedRepoId,
      query: HostedPrQuery,
      o?: CallOptions,
    ): AsyncResult<HostedPage<HostedPullRequest>> => {
      const early = abortedResult(o?.signal);
      if (early !== undefined) return early;
      const path = repoPath(repo);
      if (!path.ok) return path;
      if (query.assignee !== undefined) {
        return unsupported('assignee', 'Bitbucket Data Center pull requests have no assignees.');
      }
      const state = { open: 'OPEN', closed: 'DECLINED', merged: 'MERGED', all: 'ALL' }[
        query.state ?? 'open'
      ];
      const q: Record<string, string | undefined> = { state, order: 'NEWEST' };
      if (query.base !== undefined) {
        const b = validRefName(query.base, 'base branch');
        if (!b.ok) return b;
        q['at'] = fullRef(b.value);
      }
      const search = query.search?.trim();
      if (search !== undefined && search !== '') q['filterText'] = search;
      let index = 1;
      for (const [role, user] of [
        ['AUTHOR', query.author],
        ['REVIEWER', query.reviewer],
      ] as const) {
        if (user === undefined) continue;
        if (!validSegment(user))
          return dcFail('InvalidArgument', 'user', 'The user name is not valid.');
        q[`role.${index}`] = role;
        q[`username.${index}`] = user;
        index++;
      }
      const page = await this.#list(
        `${path.value}/pull-requests`,
        q,
        query,
        'pull request list',
        mapPullRequest,
        o,
      );
      if (!page.ok || query.head === undefined) return page;
      // Data Center cannot filter by source branch: narrow the page (which may then be short).
      const colon = query.head.indexOf(':');
      const owner = colon < 0 ? undefined : query.head.slice(0, colon).toLowerCase();
      const branch = colon < 0 ? query.head : query.head.slice(colon + 1);
      return ok({
        ...page.value,
        items: page.value.items.filter(
          (p) =>
            p.head.ref === branch &&
            (owner === undefined || p.head.repo?.owner.toLowerCase() === owner),
        ),
      });
    },

    get: async (
      repo: HostedRepoId,
      number: number,
      o?: CallOptions,
    ): AsyncResult<HostedPullRequest> => {
      const early = abortedResult(o?.signal);
      if (early !== undefined) return early;
      const got = await this.#getPr(repo, number, o);
      if (!got.ok) return got;
      const { pr, raw } = got.value;
      if (
        pr.state !== 'open' ||
        pr.mergeable !== null ||
        mergeableOf(asRec(raw['properties'])) !== null
      ) {
        return ok(pr);
      }
      // The mergeability check is a separate call; failing it only leaves `mergeable` unknown.
      const path = repoPath(repo);
      if (!path.ok) return path;
      const merge = await this.#client.json(
        { method: 'GET', path: `${path.value}/pull-requests/${pr.number}/merge` },
        o,
      );
      if (!merge.ok) {
        const c = merge.error.code;
        return c === 'Cancelled' || c === 'Timeout' ? merge : ok(pr);
      }
      const body = asRec(merge.value);
      const outcome = optStr(body, 'outcome');
      const conflicted = optBool(body, 'conflicted');
      const mergeable =
        outcome === 'CLEAN'
          ? true
          : outcome === 'CONFLICTED'
            ? false
            : conflicted === undefined
              ? null
              : !conflicted;
      return ok({ ...pr, mergeable });
    },

    create: async (
      repo: HostedRepoId,
      spec: HostedPrSpec,
      o?: CallOptions,
    ): AsyncResult<HostedPullRequest> => {
      const early = abortedResult(o?.signal);
      if (early !== undefined) return early;
      const path = repoPath(repo);
      if (!path.ok) return path;
      const mc = this.#mapCtx();
      if (!mc.ok) return mc;
      const title = spec.title.trim();
      if (title === '' || title.length > 255 || hasControlChar(title.replace(/[\t]/g, ''))) {
        return dcFail('InvalidArgument', 'title', 'The pull request title is empty or too long.');
      }
      const head = validRefName(spec.head.branch, 'head branch');
      if (!head.ok) return head;
      const base = validRefName(spec.base, 'base branch');
      if (!base.ok) return base;
      let headIdent: HostedRepoId = repo;
      if (spec.head.repo !== undefined) {
        const p = repoPath(spec.head.repo);
        if (!p.ok) return p;
        headIdent = spec.head.repo;
      }
      for (const r of spec.reviewers) {
        if (!validSegment(r))
          return dcFail('InvalidArgument', 'reviewer', 'A reviewer name is not valid.');
      }
      const ref = (id: HostedRepoId, branch: string): Rec => ({
        id: fullRef(branch),
        repository: { slug: id.name, project: { key: id.owner } },
      });
      // Labels and assignees have no Data Center equivalent and are dropped.
      const res = await this.#client.json(
        {
          method: 'POST',
          path: `${path.value}/pull-requests`,
          body: {
            title,
            description: spec.body,
            state: 'OPEN',
            fromRef: ref(headIdent, head.value),
            toRef: ref(repo, base.value),
            reviewers: spec.reviewers.map((name) => ({ user: { name } })),
            ...(spec.draft ? { draft: true } : {}),
          },
        },
        o,
      );
      if (!res.ok) return res;
      return guard('pull request', () => mapPullRequest(res.value, mc.value));
    },

    merge: async (
      repo: HostedRepoId,
      number: number,
      spec: HostedMergeSpec,
      o?: CallOptions,
    ): AsyncResult<HostedMergeResult> => {
      const early = abortedResult(o?.signal);
      if (early !== undefined) return early;
      const got = await this.#getPr(repo, number, o);
      if (!got.ok) return got;
      const { pr, raw } = got.value;
      if (pr.state !== 'open') {
        return dcFail('PreconditionFailed', 'notOpen', `Pull request #${pr.number} is not open.`, {
          reason: 'notMergeable',
          state: pr.state,
        });
      }
      if (pr.draft) {
        return dcFail('PreconditionFailed', 'draft', 'A draft pull request cannot be merged.', {
          reason: 'draft',
        });
      }
      if (
        spec.expectedHeadSha !== undefined &&
        spec.expectedHeadSha.toLowerCase() !== pr.head.sha.toLowerCase()
      ) {
        return dcFail('PreconditionFailed', 'headChanged', 'The pull request head moved.', {
          reason: 'headChanged',
          expected: spec.expectedHeadSha,
          actual: pr.head.sha,
        });
      }
      const version = optNum(raw, 'version');
      if (version === undefined) {
        return dcFail('Io', 'malformed', 'Bitbucket sent a pull request without a version.');
      }
      const path = repoPath(repo);
      if (!path.ok) return path;
      const strategyId = { merge: 'no-ff', squash: 'squash', rebase: 'rebase-ff-only' }[
        spec.method
      ];
      const message = [spec.title?.trim(), spec.message?.trim()]
        .filter((s) => s !== undefined && s !== '')
        .join('\n\n');
      const res = await this.#client.json(
        {
          method: 'POST',
          path: `${path.value}/pull-requests/${pr.number}/merge`,
          query: { version },
          body: { strategyId, ...(message === '' ? {} : { message }) },
        },
        o,
      );
      if (!res.ok) return res;
      const merged = guard('merge', () => {
        const body = reqRec(res.value, 'pullRequest');
        const done = reqStr(body, 'state', 'pullRequest') === 'MERGED';
        const sha = optStr(asRec(asRec(body['properties'])?.['mergeCommit']), 'id');
        return { merged: done, sha: done && sha !== undefined ? sha : null };
      });
      if (merged.ok && merged.value.merged && spec.deleteBranch === true && pr.head.repo !== null) {
        await this.#deleteSourceBranch(pr, o);
      }
      return merged;
    },

    review: async (
      repo: HostedRepoId,
      number: number,
      spec: HostedReviewSpec,
      o?: CallOptions,
    ): AsyncResult<HostedReview> => {
      const early = abortedResult(o?.signal);
      if (early !== undefined) return early;
      const path = repoPath(repo);
      if (!path.ok) return path;
      const n = validNumber(number);
      if (!n.ok) return n;
      const body = spec.body.trim();
      if (spec.event === 'comment' && body === '' && spec.comments.length === 0) {
        return dcFail(
          'InvalidArgument',
          'review',
          'A comment review needs a body or line comments.',
        );
      }
      for (const c of spec.comments) {
        if (
          c.path.trim() === '' ||
          hasControlChar(c.path) ||
          !Number.isSafeInteger(c.line) ||
          c.line < 1
        ) {
          return dcFail(
            'InvalidArgument',
            'comment',
            'A line comment needs a file path and a line number.',
          );
        }
      }
      const root = this.#client.root();
      if (!root.ok) return root;
      const base = `${path.value}/pull-requests/${n.value}`;
      let me: DcUser | undefined;
      if (spec.event !== 'comment') {
        const who = await this.#whoami(o);
        if (!who.ok) return who;
        me = who.value;
      }
      const posted: { readonly id: string; readonly version: number }[] = [];
      /**
       * Best effort: deletes the comments already posted, newest first, so a failed review leaves
       * nothing behind. Deliberately without the caller's signal: a cancelled review still cleans
       * up. Reports how many were posted and how many were removed again.
       */
      const rollback = async (cause: AppError, unidentified = 0): AsyncResult<never> => {
        let removed = 0;
        for (const c of [...posted].reverse()) {
          const d = await this.#client.send(
            {
              method: 'DELETE',
              path: `${base}/comments/${encodeURIComponent(c.id)}`,
              query: { version: c.version },
            },
            { timeoutMs: rollbackTimeoutMs },
          );
          if (d.ok) removed++;
        }
        const total = posted.length + unidentified;
        if (removed < total) {
          this.#ctx.logger.warn('bitbucketDc could not roll back all review comments', {
            posted: total,
            removed,
          });
        }
        return withPosted(cause, total, removed);
      };
      const post = async (payload: Rec): AsyncResult<void> => {
        const r = await this.#client.json(
          { method: 'POST', path: `${base}/comments`, body: payload },
          o,
        );
        if (!r.ok) return rollback(r.error);
        const c = guard('comment', () => {
          const rec = reqRec(r.value, 'comment');
          const id = rec['id'];
          if (typeof id !== 'number' && typeof id !== 'string')
            throw new MalformedResponse('comment.id');
          return { id: String(id), version: optNum(rec, 'version') ?? 0 };
        });
        // The comment was created but its id is unreadable: posted, yet not removable.
        if (!c.ok) return rollback(c.error, 1);
        posted.push(c.value);
        return ok(undefined);
      };
      if (body !== '') {
        const r = await post({ text: body });
        if (!r.ok) return r;
      }
      for (const c of spec.comments) {
        const text =
          c.suggestion === undefined
            ? c.body
            : `${c.body}\n\n\`\`\`suggestion\n${c.suggestion.replace(/\r\n/g, '\n')}\n\`\`\``;
        const r = await post({
          text,
          anchor: {
            path: c.path,
            line: c.line,
            lineType: c.side === 'right' ? 'ADDED' : 'REMOVED',
            fileType: c.side === 'right' ? 'TO' : 'FROM',
            diffType: 'EFFECTIVE',
          },
        });
        if (!r.ok) return r;
      }
      const webUrl = `${root.value}/projects/${encodeURIComponent(repo.owner)}/repos/${encodeURIComponent(repo.name)}/pull-requests/${n.value}/overview`;
      if (me !== undefined) {
        const status = spec.event === 'approve' ? 'APPROVED' : 'NEEDS_WORK';
        const st = await this.#client.json(
          {
            method: 'PUT',
            path: `${base}/participants/${encodeURIComponent(me.slug)}`,
            body: { user: { name: me.login }, approved: status === 'APPROVED', status },
          },
          o,
        );
        if (!st.ok) return rollback(st.error);
        return ok({ id: posted[0]?.id ?? `participant:${me.slug}`, state: spec.event, webUrl });
      }
      const first = posted[0]?.id;
      return ok({
        id: first ?? '',
        state: 'comment',
        webUrl: first === undefined ? webUrl : `${webUrl}?commentId=${encodeURIComponent(first)}`,
      });
    },

    diff: async (repo: HostedRepoId, number: number, o?: CallOptions): AsyncResult<string> => {
      const early = abortedResult(o?.signal);
      if (early !== undefined) return early;
      const path = repoPath(repo);
      if (!path.ok) return path;
      const n = validNumber(number);
      if (!n.ok) return n;
      const res = await this.#client.send(
        {
          method: 'GET',
          path: `${path.value}/pull-requests/${n.value}.diff`,
          accept: 'text',
          maxResponseBytes: maxDiffBytes,
        },
        o,
      );
      return res.ok ? ok(res.value.text) : res;
    },
  };

  /** Best effort: a failure to delete the merged source branch never fails the merge. */
  async #deleteSourceBranch(pr: HostedPullRequest, o?: CallOptions): Promise<void> {
    const src = pr.head.repo;
    if (src === null) return;
    if (!validSegment(src.owner) || !validSegment(src.name)) return;
    const res = await this.#client.send(
      {
        method: 'DELETE',
        family: 'branchUtils',
        path: `/projects/${encodeURIComponent(src.owner)}/repos/${encodeURIComponent(src.name)}/branches`,
        body: { name: fullRef(pr.head.ref), dryRun: false },
      },
      o,
    );
    if (!res.ok) {
      this.#ctx.logger.warn('bitbucketDc could not delete the source branch', {
        code: res.error.code,
      });
    }
  }

  /** Data Center has no tracker: every call is Unsupported (fewer parameters than the port are fine). */
  readonly issues = {
    list: (): AsyncResult<HostedPage<HostedIssue>> => Promise.resolve(noIssues()),
    get: (): AsyncResult<HostedIssue> => Promise.resolve(noIssues()),
    create: (): AsyncResult<HostedIssue> => Promise.resolve(noIssues()),
    update: (): AsyncResult<HostedIssue> => Promise.resolve(noIssues()),
  };

  async ciStatus(repo: HostedRepoId, ref: string, o?: CallOptions): AsyncResult<HostedCiStatus> {
    const early = abortedResult(o?.signal);
    if (early !== undefined) return early;
    const path = repoPath(repo);
    if (!path.ok) return path;
    const root = this.#client.root();
    if (!root.ok) return root;
    const target = ref.trim();
    if (target === '' || target.length > 1024 || hasControlChar(target) || target.startsWith('-')) {
      return dcFail('InvalidArgument', 'ref', 'The commit or branch name is not valid.');
    }
    let sha = target;
    if (!fullSha.test(target)) {
      const res = await this.#client.json(
        { method: 'GET', path: `${path.value}/commits`, query: { until: target, limit: 1 } },
        o,
      );
      if (!res.ok) return res;
      const resolved = guard('commit list', () => {
        const first = reqArr(reqRec(res.value, 'commits')['values'], 'commits.values')[0];
        return first === undefined ? undefined : reqStr(asRec(first), 'id', 'commit');
      });
      if (!resolved.ok) return resolved;
      if (resolved.value === undefined) {
        return dcFail('NotFound', 'noCommit', `No commit found for ${truncate(target, 80)}.`);
      }
      sha = resolved.value;
    }
    const checks: HostedCiCheck[] = [];
    let start: number | undefined;
    for (let page = 0; page < maxCiPages; page++) {
      const res = await this.#client.json(
        {
          method: 'GET',
          family: 'build',
          path: `/commits/${encodeURIComponent(sha.toLowerCase())}`,
          query: { limit: 100, start },
        },
        o,
      );
      if (!res.ok) return res;
      const parsed = guard('build status', () => {
        const body = reqRec(res.value, 'buildStatus');
        return {
          items: reqArr(body['values'], 'buildStatus.values').map(mapCiCheck),
          next: optBool(body, 'isLastPage') === false ? optNum(body, 'nextPageStart') : undefined,
        };
      });
      if (!parsed.ok) return parsed;
      checks.push(...parsed.value.items);
      start = parsed.value.next;
      if (start === undefined) break;
    }
    const web = `${root.value}/projects/${encodeURIComponent(repo.owner)}/repos/${encodeURIComponent(repo.name)}/commits/${encodeURIComponent(sha)}`;
    return ok(buildCiStatus(sha, checks, web));
  }

  async templates(repo: HostedRepoId, o?: CallOptions): AsyncResult<readonly HostedPrTemplate[]> {
    const early = abortedResult(o?.signal);
    if (early !== undefined) return early;
    const path = repoPath(repo);
    if (!path.ok) return path;
    const found = await Promise.all(
      templatePaths.map(async (t): AsyncResult<HostedPrTemplate | undefined> => {
        const raw = t.path.split('/').map(encodeURIComponent).join('/');
        const res = await this.#client.send(
          {
            method: 'GET',
            path: `${path.value}/raw/${raw}`,
            accept: 'text',
            maxResponseBytes: maxTemplateBytes,
          },
          o,
        );
        if (!res.ok) return res.error.code === 'NotFound' ? ok(undefined) : res;
        return ok(
          res.value.text.trim() === '' ? undefined : { name: t.name, body: res.value.text },
        );
      }),
    );
    const out: HostedPrTemplate[] = [];
    for (const f of found) {
      if (!f.ok) return f;
      if (f.value !== undefined) out.push(f.value);
    }
    return ok(out);
  }

  async uploadSshKey(title: string, publicKey: string, o?: CallOptions): AsyncResult<HostedSshKey> {
    const early = abortedResult(o?.signal);
    if (early !== undefined) return early;
    const label = title.trim();
    const key = publicKey.trim();
    if (label === '' || label.length > 255 || hasControlChar(label)) {
      return dcFail('InvalidArgument', 'sshKey.title', 'The SSH key title is empty or too long.');
    }
    if (!sshKeyFormat.test(key) || key.length > 16_384) {
      return dcFail('InvalidArgument', 'sshKey.format', 'The text is not an OpenSSH public key.');
    }
    const res = await this.#client.json(
      { method: 'POST', family: 'ssh', path: '/keys', body: { text: key, label } },
      o,
    );
    if (!res.ok) return res;
    return guard('ssh key', () => {
      const body = reqRec(res.value, 'sshKey');
      const id = body['id'];
      if (typeof id !== 'number' && typeof id !== 'string')
        throw new MalformedResponse('sshKey.id');
      return { id: String(id), title: optStr(body, 'label') ?? label };
    });
  }
}

function noIssues<T>(): Result<T> {
  return unsupported('issues', 'Bitbucket Data Center has no issue tracker; link Jira instead.');
}
