/** The Bitbucket Cloud 2.0 implementation of `HostingProviderPort`. */
import {
  AppError,
  abortReason,
  err,
  linkSignals,
  ok,
  timeoutSignal,
  type AsyncResult,
  type CallOptions,
  type Result,
} from '@git-averse/kernel';

import { BitbucketApi, DEFAULT_API_BASE, MAX_DIFF_BYTES, type Query } from './api.js';
import { errorFromResponse } from './errors.js';
import { isObj, num, obj, objs, parseJson, str, type Obj } from './json.js';
import {
  httpsCloneUrl,
  mapCiStatus,
  mapIssue,
  mapPullRequest,
  mapRepo,
  mapUser,
  repoIdOfFullName,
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

export const PROVIDER_ID = 'bitbucketCloud';
/** Hosts served without configuration. */
export const DEFAULT_HOSTS: readonly string[] = ['bitbucket.org', 'www.bitbucket.org'];

const DEFAULT_PER_PAGE = 30;
const MAX_PER_PAGE = 100;
const MAX_INTERNAL_PAGES = 10;
const MERGE_POLL_MS = 1000;
const MERGE_POLL_MAX = 60;

function fail(
  code: 'InvalidArgument' | 'Unsupported' | 'PreconditionFailed' | 'Io',
  key: string,
  fallback: string,
  details: Record<string, unknown> = {},
): Result<never> {
  return err(
    AppError.create({ code, message: { key: `hosting.bitbucketCloud.${key}`, fallback }, details }),
  );
}

/** `"` and `\` escaped, line breaks flattened: a Bitbucket query-language string literal. */
export function quote(text: string): string {
  return `"${text
    .replace(/[\r\n]+/g, ' ')
    .replace(/\\/g, '\\\\')
    .replace(/"/g, '\\"')}"`;
}

const segmentPattern = /^[A-Za-z0-9._~{}-]+$/;

/** One path segment, validated (no separators, no dot segments) and encoded. */
export function segment(value: string, what: string): Result<string> {
  if (!segmentPattern.test(value) || value === '.' || value === '..') {
    return fail('InvalidArgument', 'badSegment', 'The {what} "{value}" is not a valid name.', {
      what,
      value: value.slice(0, 80),
    });
  }
  return ok(encodeURIComponent(value));
}

function clampPerPage(n: number | undefined): number {
  if (n === undefined || !Number.isFinite(n)) return DEFAULT_PER_PAGE;
  return Math.min(MAX_PER_PAGE, Math.max(1, Math.trunc(n)));
}

function slugOf(name: string): string {
  return name
    .trim()
    .toLowerCase()
    .replace(/[^a-z0-9._-]+/g, '-')
    .replace(/^[-._]+|[-._]+$/g, '');
}

const shaPattern = /^[0-9a-f]{7,40}$/i;
const uuidPattern = /^\{[0-9a-f-]{36}\}$/i;
const accountIdPattern = /^(?:[0-9a-f]{24}|\d+:[0-9a-f-]{36})$/i;
const sshKeyPattern =
  /^(?:ssh-ed25519|ssh-rsa|ssh-dss|ecdsa-sha2-nistp(?:256|384|521)|sk-ssh-ed25519@openssh\.com|sk-ecdsa-sha2-nistp256@openssh\.com) [A-Za-z0-9+/]+={0,3}(?: [^\r\n]*)?$/;

function shaMatches(a: string, b: string): boolean {
  if (a === '' || b === '') return false;
  const x = a.toLowerCase();
  const y = b.toLowerCase();
  return x.startsWith(y) || y.startsWith(x);
}

type IdRef = { readonly uuid: string } | { readonly account_id: string };

/** A Bitbucket Cloud connection. */
export class BitbucketCloudProvider implements HostingProviderPort {
  readonly id = PROVIDER_ID;
  readonly #ctx: ProviderContext;
  readonly #api: BitbucketApi;
  readonly #hosts: ReadonlySet<string>;

  constructor(ctx: ProviderContext) {
    this.#ctx = ctx;
    this.#api = new BitbucketApi(ctx, ctx.baseUrl ?? DEFAULT_API_BASE);
    this.#hosts = new Set([...DEFAULT_HOSTS, ctx.host.toLowerCase()]);
  }

  matches(host: string): boolean {
    return this.#hosts.has(host.toLowerCase());
  }

  // -------------------------------------------------------------------------------------------
  // helpers
  // -------------------------------------------------------------------------------------------

  /**
   * Runs one public operation under the caller's signal and, when `o.timeoutMs` is set, one
   * deadline spanning every request, retry wait and merge poll of the operation (`Timeout` once
   * it elapses). `timeoutMs` is still forwarded so each HTTP request is bounded too.
   */
  async #bounded<T>(
    o: CallOptions | undefined,
    run: (o: CallOptions | undefined) => AsyncResult<T>,
  ): AsyncResult<T> {
    if (o?.timeoutMs === undefined) return run(o);
    const timer = timeoutSignal(this.#ctx.clock, o.timeoutMs);
    const linked = linkSignals(o.signal, timer.signal);
    try {
      const res = await run({ ...o, signal: linked.signal });
      if (!res.ok && timer.signal.aborted && res.error.code === 'Cancelled') {
        return err(abortReason(timer.signal));
      }
      return res;
    } finally {
      linked.release();
      timer.release();
    }
  }

  #repoPath(id: HostedRepoId): Result<string> {
    if (!this.matches(id.host)) {
      return fail('InvalidArgument', 'foreignHost', 'The repository is not on Bitbucket Cloud.', {
        host: id.host,
      });
    }
    const ws = segment(id.owner, 'workspace');
    if (!ws.ok) return ws;
    const slug = segment(id.name, 'repository');
    if (!slug.ok) return slug;
    return ok(`/repositories/${ws.value}/${slug.value}`);
  }

  #number(n: number): Result<number> {
    return Number.isSafeInteger(n) && n > 0
      ? ok(n)
      : fail('InvalidArgument', 'badNumber', 'The number {n} is not valid.', { n: String(n) });
  }

  async #object(url: string, o?: CallOptions): AsyncResult<Obj> {
    const res = await this.#api.json({ method: 'GET', url }, o);
    if (!res.ok) return res;
    return isObj(res.value)
      ? ok(res.value)
      : err(this.#api.parseError({ method: 'GET', url }, 'a non-object response'));
  }

  async #write(
    method: 'POST' | 'PUT' | 'DELETE',
    url: string,
    body: unknown,
    o?: CallOptions,
  ): AsyncResult<Obj> {
    const res = await this.#api.send(method, url, body, o);
    if (!res.ok) return res;
    return ok(isObj(res.value) ? res.value : {});
  }

  async #list<T>(
    path: string,
    query: Query,
    page: HostedPageQuery,
    map: (o: Obj) => T | undefined,
    o?: CallOptions,
  ): AsyncResult<HostedPage<T>> {
    let url: string;
    if (page.cursor !== undefined) {
      if (!this.#api.isApiUrl(page.cursor)) {
        return fail('InvalidArgument', 'badCursor', 'The page cursor is not valid.');
      }
      url = page.cursor;
    } else {
      url = this.#api.url(path, { ...query, pagelen: clampPerPage(page.perPage) });
    }
    const res = await this.#object(url, o);
    if (!res.ok) return res;
    const items = objs(res.value, 'values')
      .map(map)
      .filter((x): x is T => x !== undefined);
    const next = str(res.value, 'next');
    if (next !== undefined && !this.#api.isApiUrl(next)) {
      return err(this.#api.parseError({ method: 'GET', url }, 'a foreign pagination link'));
    }
    return ok({ items, nextCursor: next ?? null });
  }

  async #allPages(url: string, o?: CallOptions): AsyncResult<readonly Obj[]> {
    const out: Obj[] = [];
    let next: string | undefined = url;
    for (let i = 0; i < MAX_INTERNAL_PAGES && next !== undefined; i++) {
      const page = await this.#object(next, o);
      if (!page.ok) return page;
      out.push(...objs(page.value, 'values'));
      const link = str(page.value, 'next');
      next = link !== undefined && this.#api.isApiUrl(link) ? link : undefined;
    }
    return ok(out);
  }

  #repo(o: Obj): HostedRepo | undefined {
    return mapRepo(this.#ctx.host, o);
  }

  #pr(o: Obj): HostedPullRequest | undefined {
    return mapPullRequest(this.#ctx.host, o);
  }

  async #repoResult(res: Result<Obj>, url: string): AsyncResult<HostedRepo> {
    if (!res.ok) return res;
    const repo = this.#repo(res.value);
    return repo === undefined ? err(this.#api.parseError({ method: 'GET', url })) : ok(repo);
  }

  /** The reference Bitbucket wants for a user named by login, uuid or account id. */
  /**
   * The reference Bitbucket wants for a user named by login, uuid or account id. `memo` holds
   * the workspace member list across the logins of one operation, so it is fetched at most once.
   * A nickname match wins; a display name is used only when exactly one member carries it.
   */
  async #userRef(
    workspace: string,
    login: string,
    memo: { members?: readonly Obj[] },
    o?: CallOptions,
  ): AsyncResult<IdRef> {
    if (uuidPattern.test(login)) return ok({ uuid: login });
    if (accountIdPattern.test(login)) return ok({ account_id: login });
    const ws = segment(workspace, 'workspace');
    if (!ws.ok) return ws;
    if (memo.members === undefined) {
      const members = await this.#allPages(
        this.#api.url(`/workspaces/${ws.value}/members`, { pagelen: MAX_PER_PAGE }),
        o,
      );
      if (!members.ok) return members;
      memo.members = members.value;
    }
    const wanted = login.toLowerCase();
    const users = memo.members.map((m) => obj(m, 'user'));
    const byNick = users.find((u) => str(u, 'nickname')?.toLowerCase() === wanted);
    const byName = users.filter((u) => str(u, 'display_name')?.toLowerCase() === wanted);
    const user = byNick ?? (byName.length === 1 ? byName[0] : undefined);
    const account = str(user, 'account_id');
    if (account !== undefined) return ok({ account_id: account });
    const uuid = str(user, 'uuid');
    if (uuid !== undefined) return ok({ uuid });
    return fail('InvalidArgument', 'unknownUser', 'No member "{login}" in workspace {workspace}.', {
      login: login.slice(0, 80),
      workspace,
    });
  }

  /** The signed-in user's personal workspace slug (`username`; it can differ from the nickname). */
  async #personalWorkspace(o?: CallOptions): AsyncResult<string> {
    const url = this.#api.url('/user');
    const me = await this.#object(url, o);
    if (!me.ok) return me;
    const username = str(me.value, 'username');
    const slug = username !== undefined && username !== '' ? username : mapUser(me.value)?.login;
    return slug === undefined ? err(this.#api.parseError({ method: 'GET', url })) : ok(slug);
  }

  // -------------------------------------------------------------------------------------------
  // users and repositories
  // -------------------------------------------------------------------------------------------

  currentUser(o?: CallOptions): AsyncResult<HostedUser> {
    return this.#bounded(o, async (o) => {
      const token = await this.#ctx.token(o);
      if (!token.ok) return token;
      if (token.value === null) {
        return err(
          AppError.create({
            code: 'AuthFailed',
            message: {
              key: 'hosting.bitbucketCloud.anonymous',
              fallback: 'No credentials: sign in to Bitbucket Cloud first.',
            },
          }),
        );
      }
      const res = await this.#object(this.#api.url('/user'), o);
      if (!res.ok) return res;
      const user = mapUser(res.value);
      return user === undefined
        ? err(this.#api.parseError({ method: 'GET', url: this.#api.url('/user') }))
        : ok(user);
    });
  }

  repos(query: HostedRepoQuery, o?: CallOptions): AsyncResult<HostedPage<HostedRepo>> {
    return this.#bounded(o, async (o) => {
      let path = '/repositories';
      if (query.owner !== undefined) {
        const ws = segment(query.owner, 'workspace');
        if (!ws.ok) return ws;
        path = `/repositories/${ws.value}`;
      }
      const q =
        query.search === undefined || query.search === ''
          ? undefined
          : `name ~ ${quote(query.search)}`;
      return this.#list(
        path,
        {
          role: query.affiliation === 'mine' ? 'owner' : 'member',
          q,
          sort: '-updated_on',
        },
        query,
        (x) => this.#repo(x),
        o,
      );
    });
  }

  repo(id: HostedRepoId, o?: CallOptions): AsyncResult<HostedRepo> {
    return this.#bounded(o, async (o) => {
      const path = this.#repoPath(id);
      if (!path.ok) return path;
      const url = this.#api.url(path.value);
      return this.#repoResult(await this.#object(url, o), url);
    });
  }

  readonly forks = {
    list: (
      repo: HostedRepoId,
      page: HostedPageQuery = {},
      o?: CallOptions,
    ): AsyncResult<HostedPage<HostedRepo>> =>
      this.#bounded(o, async (o) => {
        const path = this.#repoPath(repo);
        if (!path.ok) return path;
        return this.#list(`${path.value}/forks`, {}, page, (x) => this.#repo(x), o);
      }),
    create: (repo: HostedRepoId, spec: HostedForkSpec, o?: CallOptions): AsyncResult<HostedRepo> =>
      this.#bounded(o, async (o) => {
        const path = this.#repoPath(repo);
        if (!path.ok) return path;
        const body: Record<string, unknown> = {};
        if (spec.name !== undefined) {
          if (slugOf(spec.name) === '') {
            return fail('InvalidArgument', 'badName', 'The repository name is empty.');
          }
          body['name'] = spec.name;
        }
        if (spec.owner !== undefined) {
          const ws = segment(spec.owner, 'workspace');
          if (!ws.ok) return ws;
          body['workspace'] = { slug: spec.owner };
        }
        const url = this.#api.url(`${path.value}/forks`);
        return this.#repoResult(await this.#write('POST', url, body, o), url);
      }),
  };

  createRepo(spec: HostedRepoSpec, o?: CallOptions): AsyncResult<HostedRepo> {
    return this.#bounded(o, async (o) => {
      const slug = slugOf(spec.name);
      if (slug === '') return fail('InvalidArgument', 'badName', 'The repository name is empty.');
      let owner = spec.owner;
      if (owner === undefined) {
        const me = await this.#personalWorkspace(o);
        if (!me.ok) return me;
        owner = me.value;
      }
      const path = this.#repoPath({ host: this.#ctx.host, owner, name: slug });
      if (!path.ok) return path;
      const url = this.#api.url(path.value);
      const created = await this.#write(
        'POST',
        url,
        {
          scm: 'git',
          name: spec.name.trim(),
          is_private: spec.private,
          description: spec.description ?? '',
        },
        o,
      );
      const repo = await this.#repoResult(created, url);
      if (!repo.ok || spec.initialize !== true) return repo;
      const form = new URLSearchParams({
        'README.md': `# ${spec.name.trim()}\n`,
        message: 'Initial commit',
      });
      const init = await this.#api.ok(
        {
          method: 'POST',
          url: this.#api.url(`${path.value}/src`),
          body: form.toString(),
          contentType: 'application/x-www-form-urlencoded',
        },
        o,
      );
      if (!init.ok) {
        // The repository exists; tell the caller so it is not created twice.
        return err(
          AppError.create({
            code: init.error.code,
            retryable: false,
            message: {
              key: 'hosting.bitbucketCloud.initFailed',
              fallback: 'The repository was created but its initial commit failed.',
            },
            details: {
              ...init.error.details,
              partial: true,
              repoCreated: true,
              webUrl: repo.value.webUrl,
            },
            cause: init.error,
          }),
        );
      }
      return repo;
    });
  }

  // -------------------------------------------------------------------------------------------
  // pull requests
  // -------------------------------------------------------------------------------------------

  readonly pullRequests = {
    list: (
      repo: HostedRepoId,
      query: HostedPrQuery,
      o?: CallOptions,
    ): AsyncResult<HostedPage<HostedPullRequest>> =>
      this.#bounded(o, async (o) => {
        const path = this.#repoPath(repo);
        if (!path.ok) return path;
        if (query.assignee !== undefined) {
          return fail(
            'Unsupported',
            'noAssignees',
            'Bitbucket Cloud pull requests have no assignees.',
            {
              feature: 'assignees',
            },
          );
        }
        const state = query.state ?? 'open';
        const states =
          state === 'open'
            ? ['OPEN']
            : state === 'merged'
              ? ['MERGED']
              : state === 'closed'
                ? ['DECLINED', 'SUPERSEDED']
                : ['OPEN', 'MERGED', 'DECLINED', 'SUPERSEDED'];
        const clauses: string[] = [];
        if (query.author !== undefined) clauses.push(`author.nickname = ${quote(query.author)}`);
        if (query.reviewer !== undefined)
          clauses.push(`reviewers.nickname = ${quote(query.reviewer)}`);
        if (query.head !== undefined) {
          const branch = query.head.includes(':')
            ? query.head.slice(query.head.indexOf(':') + 1)
            : query.head;
          clauses.push(`source.branch.name = ${quote(branch)}`);
        }
        if (query.base !== undefined)
          clauses.push(`destination.branch.name = ${quote(query.base)}`);
        if (query.search !== undefined && query.search !== '') {
          clauses.push(`title ~ ${quote(query.search)}`);
        }
        return this.#list(
          `${path.value}/pullrequests`,
          {
            state: states,
            q: clauses.length === 0 ? undefined : clauses.join(' AND '),
            sort: '-updated_on',
          },
          query,
          (x) => this.#pr(x),
          o,
        );
      }),

    get: (repo: HostedRepoId, number: number, o?: CallOptions): AsyncResult<HostedPullRequest> =>
      this.#bounded(o, async (o) => {
        const n = this.#number(number);
        if (!n.ok) return n;
        const path = this.#repoPath(repo);
        if (!path.ok) return path;
        const url = this.#api.url(`${path.value}/pullrequests/${n.value}`);
        const res = await this.#object(url, o);
        if (!res.ok) return res;
        const pr = this.#pr(res.value);
        if (pr === undefined) return err(this.#api.parseError({ method: 'GET', url }));
        return ok(await this.#withFullSha(pr, o));
      }),

    create: (
      repo: HostedRepoId,
      spec: HostedPrSpec,
      o?: CallOptions,
    ): AsyncResult<HostedPullRequest> =>
      this.#bounded(o, async (o) => {
        const path = this.#repoPath(repo);
        if (!path.ok) return path;
        if (spec.title.trim() === '')
          return fail('InvalidArgument', 'emptyTitle', 'The title is empty.');
        if (spec.head.branch.trim() === '' || spec.base.trim() === '') {
          return fail('InvalidArgument', 'emptyBranch', 'The head and base branches are required.');
        }
        if (spec.labels.length > 0) {
          return fail('Unsupported', 'noLabels', 'Bitbucket Cloud pull requests have no labels.', {
            feature: 'labels',
          });
        }
        if (spec.assignees.length > 0) {
          return fail(
            'Unsupported',
            'noAssignees',
            'Bitbucket Cloud pull requests have no assignees.',
            {
              feature: 'assignees',
            },
          );
        }
        const reviewers: IdRef[] = [];
        const memo: { members?: readonly Obj[] } = {};
        for (const login of spec.reviewers) {
          const ref = await this.#userRef(repo.owner, login, memo, o);
          if (!ref.ok) return ref;
          reviewers.push(ref.value);
        }
        const source: Record<string, unknown> = { branch: { name: spec.head.branch } };
        if (spec.head.repo !== undefined) {
          const head = this.#repoPath(spec.head.repo);
          if (!head.ok) return head;
          source['repository'] = { full_name: `${spec.head.repo.owner}/${spec.head.repo.name}` };
        }
        const url = this.#api.url(`${path.value}/pullrequests`);
        const res = await this.#write(
          'POST',
          url,
          {
            title: spec.title,
            description: spec.body,
            draft: spec.draft,
            source,
            destination: { branch: { name: spec.base } },
            reviewers,
          },
          o,
        );
        if (!res.ok) return res;
        const pr = this.#pr(res.value);
        if (pr === undefined) return err(this.#api.parseError({ method: 'POST', url }));
        return ok(await this.#withFullSha(pr, o));
      }),

    merge: (
      repo: HostedRepoId,
      number: number,
      spec: HostedMergeSpec,
      o?: CallOptions,
    ): AsyncResult<HostedMergeResult> =>
      this.#bounded(o, async (o) => {
        const n = this.#number(number);
        if (!n.ok) return n;
        const path = this.#repoPath(repo);
        if (!path.ok) return path;
        const prUrl = this.#api.url(`${path.value}/pullrequests/${n.value}`);
        const current = await this.#object(prUrl, o);
        if (!current.ok) return current;
        const pr = this.#pr(current.value);
        if (pr === undefined) return err(this.#api.parseError({ method: 'GET', url: prUrl }));
        if (pr.state !== 'open') {
          return fail('PreconditionFailed', 'notOpen', 'The pull request is not open.', {
            reason: 'notMergeable',
            state: pr.state,
          });
        }
        if (pr.draft) {
          return fail('PreconditionFailed', 'draft', 'The pull request is a draft.', {
            reason: 'draft',
          });
        }
        if (spec.expectedHeadSha !== undefined && !shaMatches(pr.head.sha, spec.expectedHeadSha)) {
          return fail('PreconditionFailed', 'headChanged', 'The pull request head moved.', {
            reason: 'headChanged',
          });
        }
        const strategy =
          spec.method === 'squash'
            ? 'squash'
            : spec.method === 'rebase'
              ? 'rebase_merge'
              : 'merge_commit';
        const body: Record<string, unknown> = {
          type: 'pullrequest',
          merge_strategy: strategy,
          close_source_branch: spec.deleteBranch === true,
        };
        const message = [spec.title, spec.message]
          .filter((x) => x !== undefined && x !== '')
          .join('\n\n');
        if (message !== '') body['message'] = message;
        const url = `${prUrl}/merge`;
        const raw = await this.#api.raw(
          { method: 'POST', url, body: JSON.stringify(body), contentType: 'application/json' },
          o,
        );
        if (!raw.ok) return raw;
        const res = raw.value;
        if (res.status === 202) return this.#awaitMerge(res.headers['location'], url, o);
        if (res.status >= 200 && res.status < 300)
          return ok(this.#mergeResult(parseJson(res.body)));
        if ([400, 409, 412].includes(res.status)) {
          const mapped = errorFromResponse(res, this.#ctx.clock.now(), `POST ${prUrl}/merge`);
          return err(
            AppError.create({
              code: 'PreconditionFailed',
              message: mapped.message,
              details: { ...mapped.details, reason: 'notMergeable' },
            }),
          );
        }
        return err(errorFromResponse(res, this.#ctx.clock.now(), `POST ${prUrl}/merge`));
      }),

    review: (
      repo: HostedRepoId,
      number: number,
      spec: HostedReviewSpec,
      o?: CallOptions,
    ): AsyncResult<HostedReview> =>
      this.#bounded(o, async (o) => {
        const n = this.#number(number);
        if (!n.ok) return n;
        const path = this.#repoPath(repo);
        if (!path.ok) return path;
        if (spec.event === 'comment' && spec.body.trim() === '' && spec.comments.length === 0) {
          return fail('InvalidArgument', 'emptyReview', 'The review has no text and no comments.');
        }
        for (const c of spec.comments) {
          if (c.path === '' || !Number.isSafeInteger(c.line) || c.line < 1) {
            return fail(
              'InvalidArgument',
              'badComment',
              'A line comment needs a path and a line >= 1.',
            );
          }
        }
        const pr = `${path.value}/pullrequests/${n.value}`;
        const posted: string[] = [];
        const rollback = async (cause: AppError): AsyncResult<never> => {
          let removed = 0;
          // Deliberately without the caller signal: a cancelled review must still clean up.
          for (const id of posted.reverse()) {
            const d = await this.#api.raw(
              { method: 'DELETE', url: this.#api.url(`${pr}/comments/${id}`), retry: false },
              { timeoutMs: 10_000 },
            );
            if (d.ok && d.value.status >= 200 && d.value.status < 300) removed++;
          }
          return err(
            AppError.create({
              code: cause.code,
              retryable: cause.retryable,
              message: cause.message,
              details: {
                ...cause.details,
                partial: true,
                commentsPosted: posted.length,
                commentsRolledBack: removed,
              },
              cause,
            }),
          );
        };
        let first: Obj | undefined;
        const comment = async (
          content: string,
          inline?: Record<string, unknown>,
        ): AsyncResult<Obj> => {
          const res = await this.#write(
            'POST',
            this.#api.url(`${pr}/comments`),
            { content: { raw: content }, ...(inline === undefined ? {} : { inline }) },
            o,
          );
          if (!res.ok) return res;
          const id = num(res.value, 'id');
          if (id !== undefined) posted.push(String(id));
          first ??= res.value;
          return res;
        };
        for (const c of spec.comments) {
          const text =
            c.suggestion === undefined
              ? c.body
              : `${c.body}\n\n\`\`\`suggestion\n${c.suggestion}\n\`\`\``;
          const r = await comment(text, {
            path: c.path,
            [c.side === 'left' ? 'from' : 'to']: c.line,
          });
          if (!r.ok) return rollback(r.error);
        }
        if (spec.body.trim() !== '') {
          const r = await comment(spec.body);
          if (!r.ok) return rollback(r.error);
        }
        if (spec.event !== 'comment') {
          const action = spec.event === 'approve' ? 'approve' : 'request-changes';
          const r = await this.#write('POST', this.#api.url(`${pr}/${action}`), undefined, o);
          if (!r.ok) return rollback(r.error);
        }
        const link = str(obj(obj(first, 'links'), 'html'), 'href') ?? null;
        const id = first === undefined ? undefined : num(first, 'id');
        return ok({
          id: id === undefined ? (spec.event === 'comment' ? 'comment' : spec.event) : String(id),
          state: spec.event,
          webUrl: link,
        });
      }),

    diff: (repo: HostedRepoId, number: number, o?: CallOptions): AsyncResult<string> =>
      this.#bounded(o, async (o) => {
        const n = this.#number(number);
        if (!n.ok) return n;
        const path = this.#repoPath(repo);
        if (!path.ok) return path;
        const res = await this.#api.ok(
          {
            method: 'GET',
            url: this.#api.url(`${path.value}/pullrequests/${n.value}/diff`),
            accept: 'text/plain, */*',
            maxBytes: MAX_DIFF_BYTES,
          },
          o,
        );
        if (!res.ok) return res;
        return ok(new TextDecoder().decode(res.value.body));
      }),
  };

  async #withFullSha(pr: HostedPullRequest, o?: CallOptions): Promise<HostedPullRequest> {
    const sha = pr.head.sha;
    if (sha.length >= 40 || sha === '' || pr.head.repo === null) return pr;
    const path = this.#repoPath(pr.head.repo);
    if (!path.ok) return pr;
    const res = await this.#object(
      this.#api.url(`${path.value}/commit/${encodeURIComponent(sha)}`),
      o,
    );
    const full = res.ok ? str(res.value, 'hash') : undefined;
    if (full === undefined || !/^[0-9a-f]{40}$/i.test(full) || !shaMatches(full, sha)) return pr;
    return { ...pr, head: { ...pr.head, sha: full } };
  }

  #mergeResult(json: unknown): HostedMergeResult {
    if (!isObj(json)) return { merged: true, sha: null };
    const state = str(json, 'state');
    return {
      merged: state === undefined ? true : state === 'MERGED',
      sha: str(obj(json, 'merge_commit'), 'hash') ?? null,
    };
  }

  async #awaitMerge(
    location: string | undefined,
    mergeUrl: string,
    o?: CallOptions,
  ): AsyncResult<HostedMergeResult> {
    if (location === undefined) return ok({ merged: false, sha: null });
    let status: string;
    try {
      status = new URL(location, mergeUrl).href;
    } catch {
      return err(this.#api.parseError({ method: 'POST', url: mergeUrl }, 'a bad task link'));
    }
    if (!this.#api.isApiUrl(status)) {
      return err(this.#api.parseError({ method: 'POST', url: mergeUrl }, 'a foreign task link'));
    }
    for (let i = 0; i < MERGE_POLL_MAX; i++) {
      const slept = await this.#api.sleep(MERGE_POLL_MS, o);
      if (!slept.ok) return slept;
      const res = await this.#object(status, o);
      if (!res.ok) return res;
      const task = str(res.value, 'task_status');
      if (task === 'SUCCESS') return ok(this.#mergeResult(obj(res.value, 'merge_result')));
      if (task === 'FAILED' || task === 'ERROR') {
        return fail(
          'PreconditionFailed',
          'mergeFailed',
          'Bitbucket Cloud could not merge the pull request.',
          {
            reason: 'notMergeable',
          },
        );
      }
    }
    return err(AppError.timeout(MERGE_POLL_MS * MERGE_POLL_MAX));
  }

  // -------------------------------------------------------------------------------------------
  // issues
  // -------------------------------------------------------------------------------------------

  readonly issues = {
    list: (
      repo: HostedRepoId,
      query: HostedIssueQuery,
      o?: CallOptions,
    ): AsyncResult<HostedPage<HostedIssue>> =>
      this.#bounded(o, async (o) => {
        const path = this.#repoPath(repo);
        if (!path.ok) return path;
        if (query.labels !== undefined && query.labels.length > 0) return noLabels();
        const state = query.state ?? 'open';
        const open = ['new', 'open', 'on hold'];
        const closed = ['resolved', 'duplicate', 'invalid', 'wontfix', 'closed'];
        const clauses: string[] = [];
        if (state !== 'all') {
          const set = state === 'open' ? open : closed;
          clauses.push(`(${set.map((s) => `state = ${quote(s)}`).join(' OR ')})`);
        }
        if (query.assignee !== undefined)
          clauses.push(`assignee.nickname = ${quote(query.assignee)}`);
        if (query.author !== undefined) clauses.push(`reporter.nickname = ${quote(query.author)}`);
        if (query.search !== undefined && query.search !== '')
          clauses.push(`title ~ ${quote(query.search)}`);
        return this.#list(
          `${path.value}/issues`,
          { q: clauses.length === 0 ? undefined : clauses.join(' AND '), sort: '-updated_on' },
          query,
          (x) => mapIssue(this.#ctx.host, repo, x),
          o,
        );
      }),

    get: (repo: HostedRepoId, number: number, o?: CallOptions): AsyncResult<HostedIssue> =>
      this.#bounded(o, async (o) => {
        const n = this.#number(number);
        if (!n.ok) return n;
        const path = this.#repoPath(repo);
        if (!path.ok) return path;
        const url = this.#api.url(`${path.value}/issues/${n.value}`);
        return this.#issue(repo, url, await this.#object(url, o));
      }),

    create: (
      repo: HostedRepoId,
      spec: HostedIssueSpec,
      o?: CallOptions,
    ): AsyncResult<HostedIssue> =>
      this.#bounded(o, async (o) => {
        const path = this.#repoPath(repo);
        if (!path.ok) return path;
        if (spec.title.trim() === '')
          return fail('InvalidArgument', 'emptyTitle', 'The title is empty.');
        if (spec.labels.length > 0) return noLabels();
        const body: Record<string, unknown> = { title: spec.title, content: { raw: spec.body } };
        const assignee = await this.#assignee(repo, spec.assignees, o);
        if (!assignee.ok) return assignee;
        if (assignee.value !== undefined) body['assignee'] = assignee.value;
        const url = this.#api.url(`${path.value}/issues`);
        return this.#issue(repo, url, await this.#write('POST', url, body, o));
      }),

    update: (
      repo: HostedRepoId,
      number: number,
      patch: HostedIssuePatch,
      o?: CallOptions,
    ): AsyncResult<HostedIssue> =>
      this.#bounded(o, async (o) => {
        const n = this.#number(number);
        if (!n.ok) return n;
        const path = this.#repoPath(repo);
        if (!path.ok) return path;
        if (patch.title?.trim() === '') {
          return fail('InvalidArgument', 'emptyTitle', 'The title is empty.');
        }
        if (patch.labels !== undefined && patch.labels.length > 0) return noLabels();
        const body: Record<string, unknown> = {};
        if (patch.title !== undefined) body['title'] = patch.title;
        if (patch.body !== undefined) body['content'] = { raw: patch.body };
        if (patch.state !== undefined)
          body['state'] = patch.state === 'closed' ? 'resolved' : 'open';
        if (patch.assignees !== undefined) {
          const assignee = await this.#assignee(repo, patch.assignees, o);
          if (!assignee.ok) return assignee;
          body['assignee'] = assignee.value ?? null;
        }
        const url = this.#api.url(`${path.value}/issues/${n.value}`);
        if (Object.keys(body).length === 0)
          return this.#issue(repo, url, await this.#object(url, o));
        return this.#issue(repo, url, await this.#write('PUT', url, body, o));
      }),
  };

  async #assignee(
    repo: HostedRepoId,
    logins: readonly string[],
    o?: CallOptions,
  ): AsyncResult<IdRef | undefined> {
    if (logins.length === 0) return ok(undefined);
    if (logins.length > 1) {
      return fail('Unsupported', 'singleAssignee', 'Bitbucket Cloud issues have one assignee.', {
        feature: 'multipleAssignees',
      });
    }
    const [login] = logins;
    if (login === undefined) return ok(undefined);
    return this.#userRef(repo.owner, login, {}, o);
  }

  async #issue(repo: HostedRepoId, url: string, res: Result<Obj>): AsyncResult<HostedIssue> {
    if (!res.ok) return res;
    const issue = mapIssue(this.#ctx.host, repo, res.value);
    return issue === undefined ? err(this.#api.parseError({ method: 'GET', url })) : ok(issue);
  }

  // -------------------------------------------------------------------------------------------
  // CI, templates, keys
  // -------------------------------------------------------------------------------------------

  ciStatus(repo: HostedRepoId, ref: string, o?: CallOptions): AsyncResult<HostedCiStatus> {
    return this.#bounded(o, async (o) => {
      const path = this.#repoPath(repo);
      if (!path.ok) return path;
      let sha = ref;
      if (!shaPattern.test(ref)) {
        const name = ref.replace(/^refs\/(?:heads|tags)\//, '');
        if (name === '' || name.split('/').some((p) => p === '' || p === '.' || p === '..')) {
          return fail('InvalidArgument', 'badRef', 'The ref "{ref}" is not valid.', {
            ref: ref.slice(0, 80),
          });
        }
        const encoded = name.split('/').map(encodeURIComponent).join('/');
        let resolved = await this.#object(
          this.#api.url(`${path.value}/refs/branches/${encoded}`),
          o,
        );
        if (!resolved.ok && resolved.error.code === 'NotFound') {
          resolved = await this.#object(this.#api.url(`${path.value}/refs/tags/${encoded}`), o);
        }
        if (!resolved.ok) return resolved;
        const hash = str(obj(resolved.value, 'target'), 'hash');
        if (hash === undefined) {
          return err(
            this.#api.parseError({ method: 'GET', url: this.#api.url(`${path.value}/refs`) }),
          );
        }
        sha = hash;
      }
      const statuses = await this.#allPages(
        this.#api.url(`${path.value}/commit/${encodeURIComponent(sha)}/statuses`, {
          pagelen: MAX_PER_PAGE,
        }),
        o,
      );
      if (!statuses.ok) return statuses;
      return ok(
        mapCiStatus(
          sha,
          statuses.value,
          `https://${this.#ctx.host}/${repo.owner}/${repo.name}/commits/${sha}`,
        ),
      );
    });
  }

  templates(repo: HostedRepoId): AsyncResult<readonly never[]> {
    // Bitbucket Cloud exposes no pull request template through its API.
    const path = this.#repoPath(repo);
    return Promise.resolve(path.ok ? ok([]) : path);
  }

  uploadSshKey(title: string, publicKey: string, o?: CallOptions): AsyncResult<HostedSshKey> {
    return this.#bounded(o, async (o) => {
      const label = title.trim();
      if (label === '' || /[\r\n]/.test(label)) {
        return fail('InvalidArgument', 'badKeyTitle', 'The key title must be one non-empty line.');
      }
      const key = publicKey.trim();
      if (!sshKeyPattern.test(key)) {
        return fail('InvalidArgument', 'badKey', 'The text is not a single OpenSSH public key.');
      }
      const me = await this.#object(this.#api.url('/user'), o);
      if (!me.ok) return me;
      const account = str(me.value, 'account_id') ?? str(me.value, 'uuid');
      if (account === undefined)
        return err(this.#api.parseError({ method: 'GET', url: this.#api.url('/user') }));
      const url = this.#api.url(`/users/${encodeURIComponent(account)}/ssh-keys`);
      const res = await this.#write('POST', url, { key, label }, o);
      if (!res.ok) return res;
      const id =
        str(res.value, 'uuid') ??
        (num(res.value, 'id') === undefined ? undefined : String(num(res.value, 'id')));
      if (id === undefined) return err(this.#api.parseError({ method: 'POST', url }));
      return ok({ id, title: str(res.value, 'label') ?? label });
    });
  }
}

function noLabels(): Result<never> {
  return fail('Unsupported', 'noLabels', 'Bitbucket Cloud has no labels.', { feature: 'labels' });
}

export { httpsCloneUrl, repoIdOfFullName };
