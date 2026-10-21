/**
 * `PullRequestService`: pull requests of the repository's hosted remote — list with filters
 * (F-105), create with templates and drafts (F-104, F-113), detail, merge and review (F-114,
 * F-116), diff (F-115), and checkout into a branch or a new worktree, also from forks (F-106).
 *
 * Checkout uses the remote services (adding a fork's remote and fetching it, both undoable) and
 * the local branch/worktree commands, so every git change is journaled. A failure after a fork
 * remote was added removes that remote again (rollback).
 */
import { parseRefName } from '@git-averse/domain';
import { ok, type AsyncResult, type CallOptions, type Result } from '@git-averse/kernel';

import type { CommandResult, RunOptions } from '../commands/index.js';
import type { CheckoutPolicy, CheckoutResult, WorktreeAddResult } from '../local/index.js';
import type { FetchOutcome, Remote } from '../remote/index.js';
import type { RepositorySession } from '../session/index.js';

import { integrationFail, sameText } from './internal/support.js';
import { checkNumber, resolveMe } from './issues.js';
import type {
  HostedMergeResult,
  HostedMergeSpec,
  HostedPage,
  HostedPrQuery,
  HostedPrSpec,
  HostedPrTemplate,
  HostedPullRequest,
  HostedRepoId,
  HostedReview,
  HostedReviewSpec,
} from './ports.js';
import type { HostedRemote, RemoteMatcher } from './remote-matcher.js';
import { sameRepo } from './remote-url.js';

/** Fetches one refspec from a remote (`git fetch <remote> <refspec>`); for deleted forks. */
export interface PullRequestRefFetcher {
  fetchRef(
    session: RepositorySession,
    remote: string,
    refspec: string,
    o?: CallOptions,
  ): AsyncResult<void>;
}

/** Dependencies of {@link PullRequestService} (structural subsets of the M-20/M-27 facades). */
export interface PullRequestServiceDeps {
  readonly matcher: Pick<RemoteMatcher, 'primary' | 'match'>;
  readonly remotes: {
    list(session: RepositorySession, o?: CallOptions): AsyncResult<readonly Remote[]>;
    add(
      session: RepositorySession,
      req: { readonly name: string; readonly url: string },
      o?: RunOptions,
    ): AsyncResult<CommandResult<Remote>>;
    /** Rollback of an added fork remote; its outcome is not reported (best effort). */
    remove(session: RepositorySession, name: string, o?: RunOptions): AsyncResult<unknown>;
  };
  readonly fetch: {
    fetch(
      session: RepositorySession,
      req: { readonly remotes: readonly string[] },
      o?: RunOptions,
    ): AsyncResult<FetchOutcome>;
  };
  readonly branches: {
    checkout(
      session: RepositorySession,
      target: string,
      opts: { readonly policy: CheckoutPolicy; readonly createBranch?: string },
      o?: RunOptions,
    ): AsyncResult<CommandResult<CheckoutResult>>;
    /** M-20's checkout and worktree add start from the resolved commit, so tracking is set here. */
    setUpstream(
      session: RepositorySession,
      branch: string,
      upstream: string | null,
      o?: RunOptions,
    ): AsyncResult<CommandResult>;
  };
  readonly worktrees: {
    add(
      session: RepositorySession,
      opts: {
        readonly path: string;
        readonly branch?: string;
        readonly newBranch?: string;
        readonly commitish?: string;
      },
      o?: RunOptions,
    ): AsyncResult<CommandResult<WorktreeAddResult>>;
  };
  /** Fetches `checkoutRef` when the head repository is gone; absent: such PRs fail. */
  readonly refFetcher?: PullRequestRefFetcher;
}

/** Quick filters of the PR list (F-105). */
export type PullRequestFilter = 'all' | 'mine' | 'reviewRequested' | 'assigned';

/** Input of {@link PullRequestService.list}. `'@me'` in author/assignee/reviewer is the account. */
export interface PullRequestListQuery extends HostedPrQuery {
  readonly filter?: PullRequestFilter;
  /** Remote whose hosted repository to list (default the primary one). */
  readonly remote?: string;
}

/** Input of {@link PullRequestService.create} (F-104, F-113). */
export interface PullRequestCreateRequest {
  readonly title: string;
  /** Absent: the repository's PR template (`template`), else empty. */
  readonly body?: string;
  /** Name of the template to use (default the first one) when `body` is absent. */
  readonly template?: string;
  /** Head branch name (short). */
  readonly branch: string;
  /** The git remote the head branch was pushed to (a fork); default the branch's upstream remote. */
  readonly headRemote?: string;
  /** Base branch; default the repository's default branch. */
  readonly base?: string;
  readonly draft?: boolean;
  readonly reviewers?: readonly string[];
  readonly assignees?: readonly string[];
  readonly labels?: readonly string[];
  /** Base repository's remote (default the primary one). */
  readonly remote?: string;
}

/** Input of {@link PullRequestService.checkout}. */
export interface PullRequestCheckoutOptions {
  /** `branch` (default): switch this worktree; `worktree`: a new linked worktree. */
  readonly mode?: 'branch' | 'worktree';
  /** Native absolute path of the new worktree (default `<repo>-pr-<n>` next to the repo). */
  readonly worktreePath?: string;
  /** Local branch name (default: the head branch, `<owner>-<branch>` for forks). */
  readonly branchName?: string;
  /** Local changes on switch (default `refuse`). */
  readonly policy?: CheckoutPolicy;
  /** Base repository's remote (default the primary one). */
  readonly remote?: string;
}

/** Outcome of a PR checkout. */
export interface PullRequestCheckoutResult {
  readonly pullRequest: HostedPullRequest;
  readonly branch: string;
  /** The remote the head was fetched from. */
  readonly remote: string;
  /** A fork remote was added for this checkout. */
  readonly addedRemote: boolean;
  /** The local branch existed already (tracking the PR head) and was reused. */
  readonly reusedBranch: boolean;
  /**
   * The new branch tracks the PR head's remote-tracking branch. False when the head came from
   * a PR ref (`origin/pr/7`, nothing to track) or setting the upstream failed (the checkout
   * stands; the branch just has no upstream).
   */
  readonly tracking: boolean;
  /** What the branch was created from (`origin/feature`, `origin/pr/7`). */
  readonly startPoint: string;
  readonly worktreePath?: string;
  /** Journal entries of the git changes (remote add, checkout / worktree add). */
  readonly journalEntryIds: readonly string[];
}

/**
 * `<repo>-pr-<n>` next to the repository's worktree, keeping the path's separator style.
 *
 * @returns `undefined` for a bare repository.
 */
export function defaultWorktreePath(worktree: string | null, prNumber: number): string | undefined {
  if (worktree === null) return undefined;
  const trimmed = worktree.replace(/[\\/]+$/, '');
  if (trimmed.length === 0) return undefined;
  return `${trimmed}-pr-${String(prNumber)}`;
}

/** A remote name for a fork owner: `[A-Za-z0-9._-]`, unique among `taken`. */
export function forkRemoteName(owner: string, taken: ReadonlySet<string>): string {
  let base = owner
    .normalize('NFKD')
    .replace(/\p{M}+/gu, '')
    .replace(/[^A-Za-z0-9._-]+/g, '-')
    .replace(/^[-.]+|[-.]+$/g, '')
    .replace(/\.{2,}/g, '.')
    .slice(0, 64);
  if (base.length === 0 || base.toLowerCase().endsWith('.lock')) base = 'fork';
  let name = base;
  for (let i = 2; taken.has(name); i++) name = `${base}-${String(i)}`;
  return name;
}

const maxTitleLength = 1024;
const noNames: ReadonlySet<string> = new Set();

/** A valid short branch name that git cannot mistake for an option. */
function isBranchName(name: string): boolean {
  return !name.startsWith('-') && parseRefName(`refs/heads/${name}`).ok;
}

/** Pull requests of a repository's hosted remote. */
export class PullRequestService {
  readonly #deps: PullRequestServiceDeps;

  constructor(deps: PullRequestServiceDeps) {
    this.#deps = deps;
  }

  /** The hosted remote PR operations use (`remote`, else upstream/origin). */
  context(session: RepositorySession, remote?: string, o?: CallOptions): AsyncResult<HostedRemote> {
    return this.#deps.matcher.primary(session, remote, o);
  }

  /**
   * Lists pull requests (F-105). Filters: `mine` (author is the account), `assigned`,
   * `reviewRequested`; `'@me'` in explicit fields works the same way.
   *
   * @returns Err with `AuthFailed` (`reason: 'anonymous'`) when a personal filter is used
   * without an account, `NotFound` when no remote is hosted, and the provider's errors.
   */
  async list(
    session: RepositorySession,
    query: PullRequestListQuery = {},
    o?: CallOptions,
  ): AsyncResult<HostedPage<HostedPullRequest>> {
    const { filter, remote, ...rest } = query;
    const ctx = await this.context(session, remote, o);
    if (!ctx.ok) return ctx;
    const withFilter: HostedPrQuery = {
      ...rest,
      ...(filter === 'mine' ? { author: '@me' } : {}),
      ...(filter === 'assigned' ? { assignee: '@me' } : {}),
      ...(filter === 'reviewRequested' ? { reviewer: '@me' } : {}),
    };
    const login = ctx.value.account?.login;
    const me = resolveMe(withFilter, login);
    if (!me.ok) return me;
    let q = me.value;
    if (q.reviewer === '@me') {
      if (login === undefined) {
        return integrationFail(
          'AuthFailed',
          'account.required',
          'Connect an account to filter by your own items.',
          {
            reason: 'anonymous',
          },
        );
      }
      q = { ...q, reviewer: login };
    }
    return ctx.value.provider.pullRequests.list(ctx.value.repo, q, o);
  }

  /** One pull request. */
  async get(
    session: RepositorySession,
    number: number,
    o?: CallOptions & { readonly remote?: string },
  ): AsyncResult<HostedPullRequest> {
    const n = checkNumber(number);
    if (!n.ok) return n;
    const ctx = await this.context(session, o?.remote, o);
    if (!ctx.ok) return ctx;
    return ctx.value.provider.pullRequests.get(ctx.value.repo, number, o);
  }

  /** The open pull request whose head is `branch` (short name) on the hosted repository. */
  async forBranch(
    session: RepositorySession,
    branch: string,
    o?: CallOptions,
  ): AsyncResult<HostedPullRequest | undefined> {
    const ctx = await this.context(session, undefined, o);
    if (!ctx.ok) return ctx;
    const page = await ctx.value.provider.pullRequests.list(
      ctx.value.repo,
      { state: 'open', head: branch, perPage: 10 },
      o,
    );
    if (!page.ok) return page;
    return ok(page.value.items.find((p) => p.head.ref === branch));
  }

  /** PR templates of the repository (F-113). */
  async templates(
    session: RepositorySession,
    o?: CallOptions,
  ): AsyncResult<readonly HostedPrTemplate[]> {
    const ctx = await this.context(session, undefined, o);
    if (!ctx.ok) return ctx;
    return ctx.value.provider.templates(ctx.value.repo, o);
  }

  /**
   * Creates a pull request (F-104) from `branch`, which must already be pushed. A head pushed
   * to a fork (`headRemote`, or the branch's upstream remote) becomes a cross-repository PR.
   *
   * @returns Err with `InvalidArgument` (empty title or branch, no base), `NotFound`, and the
   * provider's errors (`PreconditionFailed` `alreadyExists`, ...).
   */
  async create(
    session: RepositorySession,
    req: PullRequestCreateRequest,
    o?: CallOptions,
  ): AsyncResult<HostedPullRequest> {
    const title = req.title.trim();
    if (title.length === 0 || title.length > maxTitleLength) {
      return integrationFail('InvalidArgument', 'pr.invalidTitle', 'Enter a title.');
    }
    const branch = req.branch.replace(/^refs\/heads\//, '');
    if (branch.length === 0) {
      return integrationFail('InvalidArgument', 'pr.invalidBranch', 'Choose a branch.');
    }
    const ctx = await this.context(session, req.remote, o);
    if (!ctx.ok) return ctx;
    const base = ctx.value;
    const headRepo = await this.#headRepo(session, base, branch, req.headRemote, o);
    if (!headRepo.ok) return headRepo;
    let baseBranch = req.base;
    if (baseBranch === undefined) {
      const repo = await base.provider.repo(base.repo, o);
      if (!repo.ok) return repo;
      if (repo.value.defaultBranch === null) {
        return integrationFail('InvalidArgument', 'pr.noBase', 'Choose the base branch.');
      }
      baseBranch = repo.value.defaultBranch;
    }
    if (headRepo.value === undefined && baseBranch === branch) {
      return integrationFail(
        'InvalidArgument',
        'pr.sameBranch',
        'The head and base branch are the same.',
      );
    }
    let body = req.body;
    if (body === undefined) {
      const templates = await base.provider.templates(base.repo, o);
      if (!templates.ok) return templates;
      const t =
        req.template === undefined
          ? templates.value[0]
          : templates.value.find((x) => sameText(x.name, req.template ?? ''));
      if (req.template !== undefined && t === undefined) {
        return integrationFail(
          'NotFound',
          'pr.templateNotFound',
          'The PR template {name} does not exist.',
          {
            name: req.template,
          },
        );
      }
      body = t?.body ?? '';
    }
    const spec: HostedPrSpec = {
      title,
      body,
      head: headRepo.value === undefined ? { branch } : { branch, repo: headRepo.value },
      base: baseBranch,
      draft: req.draft ?? false,
      reviewers: [...(req.reviewers ?? [])],
      assignees: [...(req.assignees ?? [])],
      labels: [...(req.labels ?? [])],
    };
    return base.provider.pullRequests.create(base.repo, spec, o);
  }

  /** Merges a pull request (F-114). Not journaled: it changes the server, not the repository. */
  async merge(
    session: RepositorySession,
    number: number,
    spec: HostedMergeSpec,
    o?: CallOptions,
  ): AsyncResult<HostedMergeResult> {
    const n = checkNumber(number);
    if (!n.ok) return n;
    const ctx = await this.context(session, undefined, o);
    if (!ctx.ok) return ctx;
    return ctx.value.provider.pullRequests.merge(ctx.value.repo, number, spec, o);
  }

  /** Submits a review with line comments and suggestions (F-116). */
  async review(
    session: RepositorySession,
    number: number,
    spec: HostedReviewSpec,
    o?: CallOptions,
  ): AsyncResult<HostedReview> {
    const n = checkNumber(number);
    if (!n.ok) return n;
    for (const c of spec.comments) {
      if (c.path.length === 0 || !Number.isSafeInteger(c.line) || c.line <= 0) {
        return integrationFail(
          'InvalidArgument',
          'pr.invalidComment',
          'A review comment has no valid line.',
          {
            path: c.path,
          },
        );
      }
    }
    const ctx = await this.context(session, undefined, o);
    if (!ctx.ok) return ctx;
    return ctx.value.provider.pullRequests.review(ctx.value.repo, number, spec, o);
  }

  /** The unified diff of a pull request (F-115). */
  async diff(session: RepositorySession, number: number, o?: CallOptions): AsyncResult<string> {
    const n = checkNumber(number);
    if (!n.ok) return n;
    const ctx = await this.context(session, undefined, o);
    if (!ctx.ok) return ctx;
    return ctx.value.provider.pullRequests.diff(ctx.value.repo, number, o);
  }

  /**
   * Checks out a pull request (F-106): fetches its head (adding the fork's remote when no
   * remote points at it, or fetching `checkoutRef` from the base remote when the fork is gone),
   * then creates or reuses a local branch tracking the head and switches to it, or adds a new
   * worktree on it.
   *
   * @returns Err with `NotFound` (`reason: 'headUnavailable'`) when the head cannot be fetched,
   * `PreconditionFailed` (`reason: 'branchExists'`) when the local name is taken by an
   * unrelated branch, `InvalidArgument` (worktree mode in a bare repository without a path),
   * and the remote/branch/worktree commands' errors (`UnstagedChanges` for `policy: 'refuse'`).
   */
  async checkout(
    session: RepositorySession,
    pr: number | HostedPullRequest,
    opts: PullRequestCheckoutOptions = {},
    o?: RunOptions,
  ): AsyncResult<PullRequestCheckoutResult> {
    const ctx = await this.context(session, opts.remote, o);
    if (!ctx.ok) return ctx;
    const base = ctx.value;
    let pull: HostedPullRequest;
    if (typeof pr === 'number') {
      const n = checkNumber(pr);
      if (!n.ok) return n;
      const got = await base.provider.pullRequests.get(base.repo, pr, o);
      if (!got.ok) return got;
      pull = got.value;
    } else {
      pull = pr;
    }
    // The head branch name comes from the server: never let it reach git unchecked.
    if (!isBranchName(pull.head.ref)) {
      return integrationFail(
        'InvalidArgument',
        'pr.invalidHead',
        'The pull request has an invalid branch name.',
        {
          ref: pull.head.ref,
        },
      );
    }
    // A caller-chosen name is checked before anything touches git (no remote to roll back).
    if (opts.branchName !== undefined && !isBranchName(opts.branchName)) {
      return integrationFail('InvalidArgument', 'pr.invalidBranch', 'Invalid branch name.', {
        name: opts.branchName,
      });
    }
    const mode = opts.mode ?? 'branch';
    let worktreePath: string | undefined;
    if (mode === 'worktree') {
      worktreePath = opts.worktreePath ?? defaultWorktreePath(session.info.worktree, pull.number);
      if (worktreePath === undefined) {
        return integrationFail(
          'InvalidArgument',
          'pr.worktreePath',
          'Choose a folder for the worktree.',
        );
      }
    }
    const journal: string[] = [];
    const source = await this.#fetchHead(session, base, pull, journal, o);
    if (!source.ok) return source;
    const { remote, startPoint, addedRemote, trackingRef } = source.value;
    const rollback = async <T>(r: Result<T>): Promise<Result<T>> => {
      // The fork remote was added for this checkout only; removing it also drops its
      // remote-tracking refs. Never pass the caller's signal: a cancelled checkout must still
      // clean up.
      if (addedRemote) await this.#deps.remotes.remove(session, remote);
      return r;
    };
    const local = await this.#localBranch(session, base, pull, trackingRef, opts.branchName, o);
    if (!local.ok) return rollback(local);
    const { name, reuse } = local.value;
    const policy = opts.policy ?? 'refuse';
    if (mode === 'branch') {
      const r = reuse
        ? await this.#deps.branches.checkout(session, name, { policy }, o)
        : await this.#deps.branches.checkout(
            session,
            startPoint,
            { policy, createBranch: name },
            o,
          );
      if (!r.ok) return rollback(r);
      if (r.value.journalEntryId !== undefined) journal.push(r.value.journalEntryId);
    } else {
      const path = worktreePath ?? '';
      const r = await this.#deps.worktrees.add(
        session,
        reuse ? { path, branch: name } : { path, newBranch: name, commitish: startPoint },
        o,
      );
      if (!r.ok) return rollback(r);
      if (r.value.journalEntryId !== undefined) journal.push(r.value.journalEntryId);
      worktreePath = r.value.value.path;
    }
    let tracking = reuse;
    if (!reuse && trackingRef !== undefined) {
      const up = await this.#deps.branches.setUpstream(session, name, startPoint, o);
      if (up.ok) {
        tracking = true;
        if (up.value.journalEntryId !== undefined) journal.push(up.value.journalEntryId);
      }
    }
    return ok({
      pullRequest: pull,
      branch: name,
      remote,
      addedRemote,
      reusedBranch: reuse,
      tracking,
      startPoint,
      ...(worktreePath === undefined ? {} : { worktreePath }),
      journalEntryIds: journal,
    });
  }

  /** The fork a head branch lives in, or `undefined` for the base repository itself. */
  async #headRepo(
    session: RepositorySession,
    base: HostedRemote,
    branch: string,
    headRemote: string | undefined,
    o?: CallOptions,
  ): AsyncResult<HostedRepoId | undefined> {
    let remoteName = headRemote;
    if (remoteName === undefined) {
      const refs = await session.engine.refs.list(
        session.info,
        { patterns: [`refs/heads/${branch}`] },
        o,
      );
      if (!refs.ok) return refs;
      remoteName = refs.value.find((r) => r.name === `refs/heads/${branch}`)?.upstreamRemote;
      if (remoteName === undefined) return ok(undefined);
    }
    const all = await this.#deps.matcher.match(session, o);
    if (!all.ok) return all;
    const hit = all.value.find((r) => r.remote === remoteName);
    if (hit === undefined) {
      if (headRemote === undefined) return ok(undefined);
      return integrationFail(
        'NotFound',
        'pr.headRemote',
        'The remote {remote} is not on a connected hosting service.',
        {
          remote: headRemote,
        },
      );
    }
    return ok(sameRepo(hit.repo, base.repo) ? undefined : hit.repo);
  }

  async #fetchHead(
    session: RepositorySession,
    base: HostedRemote,
    pr: HostedPullRequest,
    journal: string[],
    o?: RunOptions,
  ): AsyncResult<{
    readonly remote: string;
    readonly startPoint: string;
    readonly trackingRef: string | undefined;
    readonly addedRemote: boolean;
  }> {
    const head = pr.head;
    let remote: string | undefined;
    let addedRemote = false;
    if (head.repo !== null) {
      if (sameRepo(head.repo, base.repo)) {
        remote = base.remote;
      } else {
        const all = await this.#deps.matcher.match(session, o);
        if (!all.ok) return all;
        const headRepo = head.repo;
        remote = all.value.find((r) => sameRepo(r.repo, headRepo))?.remote;
        if (remote === undefined && head.cloneUrl !== null) {
          // Every configured remote (hosted or not) and every remote-tracking namespace left
          // behind by a removed remote is taken.
          const configured = await this.#deps.remotes.list(session, o);
          if (!configured.ok) return configured;
          const listed = await session.engine.refs.list(
            session.info,
            { patterns: ['refs/remotes/'] },
            o,
          );
          if (!listed.ok) return listed;
          const taken = new Set(configured.value.map((r) => r.name));
          for (const r of listed.value)
            taken.add(r.name.slice('refs/remotes/'.length).split('/')[0] ?? '');
          const name = forkRemoteName(head.repo.owner, taken);
          const added = await this.#deps.remotes.add(session, { name, url: head.cloneUrl }, o);
          if (!added.ok) return added;
          if (added.value.journalEntryId !== undefined) journal.push(added.value.journalEntryId);
          remote = name;
          addedRemote = true;
        }
      }
    }
    if (remote !== undefined) {
      const fetched = await this.#deps.fetch.fetch(session, { remotes: [remote] }, o);
      if (fetched.ok && fetched.value.journalEntryId !== undefined) {
        journal.push(fetched.value.journalEntryId);
      }
      if (!fetched.ok) {
        if (addedRemote) await this.#deps.remotes.remove(session, remote);
        return fetched;
      }
      const tracking = `refs/remotes/${remote}/${head.ref}`;
      const exists = await session.engine.refs.list(session.info, { patterns: [tracking] }, o);
      if (!exists.ok) return exists;
      if (exists.value.some((r) => r.name === tracking)) {
        return ok({
          remote,
          startPoint: `${remote}/${head.ref}`,
          trackingRef: tracking,
          addedRemote,
        });
      }
      if (addedRemote) {
        // The fork exists but the branch is gone: drop the remote again, try the PR ref.
        await this.#deps.remotes.remove(session, remote);
        journal.length = 0;
        addedRemote = false;
      }
    }
    const fetcher = this.#deps.refFetcher;
    if (pr.checkoutRef === undefined || fetcher === undefined) {
      return integrationFail(
        'NotFound',
        'pr.headUnavailable',
        'The branch of pull request #{number} is no longer available.',
        { reason: 'headUnavailable', number: pr.number },
      );
    }
    const target = `refs/remotes/${base.remote}/pr/${String(pr.number)}`;
    const fetched = await fetcher.fetchRef(session, base.remote, `+${pr.checkoutRef}:${target}`, o);
    if (!fetched.ok) return fetched;
    return ok({
      remote: base.remote,
      startPoint: `${base.remote}/pr/${String(pr.number)}`,
      trackingRef: undefined,
      addedRemote: false,
    });
  }

  async #localBranch(
    session: RepositorySession,
    base: HostedRemote,
    pr: HostedPullRequest,
    trackingRef: string | undefined,
    explicit: string | undefined,
    o?: CallOptions,
  ): AsyncResult<{ readonly name: string; readonly reuse: boolean }> {
    const refs = await session.engine.refs.list(session.info, { patterns: ['refs/heads/'] }, o);
    if (!refs.ok) return refs;
    const byName = new Map(refs.value.map((r) => [r.name.slice('refs/heads/'.length), r]));
    const fork = pr.head.repo !== null && !sameRepo(pr.head.repo, base.repo);
    const candidates =
      explicit === undefined
        ? [
            // `owner-branch`: `owner/branch` would be ambiguous with the fork remote's
            // `refs/remotes/owner/branch`. The owner comes from the server and may hold
            // characters git refuses (`~user` on Bitbucket DC), so it is sanitised like a
            // remote name; a name that is still invalid falls through to `pr/<n>`.
            fork ? `${forkRemoteName(pr.head.repo.owner, noNames)}-${pr.head.ref}` : pr.head.ref,
            `pr/${String(pr.number)}`,
          ].filter(isBranchName)
        : [explicit];
    for (const name of candidates) {
      const existing = byName.get(name);
      if (existing === undefined) return ok({ name, reuse: false });
      if (trackingRef !== undefined && existing.upstream === trackingRef)
        return ok({ name, reuse: true });
    }
    return integrationFail(
      'PreconditionFailed',
      'pr.branchExists',
      'A different branch named {name} exists already; choose another name.',
      { reason: 'branchExists', name: candidates[0] ?? '' },
    );
  }
}
