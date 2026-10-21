/**
 * `IssueService` (F-123): list, filter, read, create and edit the issues of a repository's
 * tracker (its default tracker, F-125).
 */
import { ok, type AsyncResult, type CallOptions, type Result } from '@git-averse/kernel';

import type { RepositorySession } from '../session/index.js';

import { integrationFail } from './internal/support.js';
import type {
  HostedIssue,
  HostedIssuePatch,
  HostedIssueQuery,
  HostedIssueSpec,
  HostedPage,
  HostedRepoId,
  HostingProviderPort,
} from './ports.js';
import { matchAccount, type HostingAccount, type ProviderRegistry } from './registry.js';
import type { RemoteMatcher } from './remote-matcher.js';
import type { DefaultTrackerService } from './trackers.js';

/** The resolved tracker of a repository. */
export interface IssueTracker {
  readonly providerId: string;
  readonly repo: HostedRepoId;
  readonly provider: HostingProviderPort;
  readonly account: HostingAccount | null;
}

/** Input of {@link IssueService.list}. `'@me'` in `assignee`/`author` means the account. */
export type IssueListQuery = HostedIssueQuery;

/** Input of {@link IssueService.create}; absent lists are empty. */
export interface IssueCreateRequest {
  readonly title: string;
  readonly body?: string;
  readonly labels?: readonly string[];
  readonly assignees?: readonly string[];
}

/** Dependencies of {@link IssueService}. */
export interface IssueServiceDeps {
  readonly registry: ProviderRegistry;
  readonly matcher: Pick<RemoteMatcher, 'primary'>;
  readonly accounts: { list(o?: CallOptions): AsyncResult<readonly HostingAccount[]> };
  readonly trackers: Pick<DefaultTrackerService, 'get'>;
}

const maxTitleLength = 1024;

/** Issues of a repository's tracker. */
export class IssueService {
  readonly #deps: IssueServiceDeps;

  constructor(deps: IssueServiceDeps) {
    this.#deps = deps;
  }

  /**
   * The tracker of `session` (F-125), or `null` when it is set to `none`.
   *
   * @returns Err with `NotFound` (`reason: 'noHostedRemote'` / `'unknownProvider'`).
   */
  async tracker(session: RepositorySession, o?: CallOptions): AsyncResult<IssueTracker | null> {
    const t = await this.#deps.trackers.get(session.id, o);
    if (!t.ok) return t;
    const cfg = t.value.config;
    switch (cfg.kind) {
      case 'none':
        return ok(null);
      case 'remote': {
        const p = await this.#deps.matcher.primary(session, cfg.remote, o);
        if (!p.ok) return p;
        return ok({
          providerId: p.value.providerId,
          repo: p.value.repo,
          provider: p.value.provider,
          account: p.value.account,
        });
      }
      case 'repository': {
        const accounts = await this.#deps.accounts.list(o);
        if (!accounts.ok) return accounts;
        const repo = { host: cfg.host, owner: cfg.owner, name: cfg.name };
        const account = matchAccount(accounts.value, repo, cfg.providerId) ?? null;
        const provider =
          account === null
            ? this.#deps.registry.anonymous(cfg.providerId, cfg.host)
            : this.#deps.registry.forAccount(account);
        if (provider === undefined) {
          return integrationFail('NotFound', 'provider.unknown', 'Unknown hosting provider {id}.', {
            id: cfg.providerId,
            reason: 'unknownProvider',
          });
        }
        return ok({ providerId: cfg.providerId, repo, provider, account });
      }
    }
  }

  /** Lists issues (F-123); `'@me'` filters by the connected account. */
  async list(
    session: RepositorySession,
    query: IssueListQuery = {},
    o?: CallOptions,
  ): AsyncResult<HostedPage<HostedIssue>> {
    const t = await this.#required(session, o);
    if (!t.ok) return t;
    const me = t.value.account?.login;
    const q = resolveMe(query, me);
    if (!q.ok) return q;
    return t.value.provider.issues.list(t.value.repo, q.value, o);
  }

  /** One issue. */
  async get(session: RepositorySession, number: number, o?: CallOptions): AsyncResult<HostedIssue> {
    const n = checkNumber(number);
    if (!n.ok) return n;
    const t = await this.#required(session, o);
    if (!t.ok) return t;
    return t.value.provider.issues.get(t.value.repo, number, o);
  }

  /** Creates an issue. Err with `InvalidArgument` for an empty or overlong title. */
  async create(
    session: RepositorySession,
    req: IssueCreateRequest,
    o?: CallOptions,
  ): AsyncResult<HostedIssue> {
    const title = req.title.trim();
    if (title.length === 0 || title.length > maxTitleLength) {
      return integrationFail('InvalidArgument', 'issue.invalidTitle', 'Enter a title.');
    }
    const t = await this.#required(session, o);
    if (!t.ok) return t;
    const spec: HostedIssueSpec = {
      title,
      body: req.body ?? '',
      labels: [...(req.labels ?? [])],
      assignees: [...(req.assignees ?? [])],
    };
    return t.value.provider.issues.create(t.value.repo, spec, o);
  }

  /** Edits an issue (title, body, state, labels, assignees). */
  async update(
    session: RepositorySession,
    number: number,
    patch: HostedIssuePatch,
    o?: CallOptions,
  ): AsyncResult<HostedIssue> {
    const n = checkNumber(number);
    if (!n.ok) return n;
    if (patch.title !== undefined) {
      const title = patch.title.trim();
      if (title.length === 0 || title.length > maxTitleLength) {
        return integrationFail('InvalidArgument', 'issue.invalidTitle', 'Enter a title.');
      }
    }
    const t = await this.#required(session, o);
    if (!t.ok) return t;
    return t.value.provider.issues.update(t.value.repo, number, patch, o);
  }

  async #required(session: RepositorySession, o?: CallOptions): AsyncResult<IssueTracker> {
    const t = await this.tracker(session, o);
    if (!t.ok) return t;
    if (t.value === null) {
      return integrationFail(
        'PreconditionFailed',
        'tracker.none',
        'This repository has no issue tracker.',
        {
          reason: 'noTracker',
        },
      );
    }
    return ok(t.value);
  }
}

/** Replaces `'@me'` by `login`; Err with `AuthFailed` when anonymous. */
export function resolveMe<Q extends { readonly assignee?: string; readonly author?: string }>(
  query: Q,
  login: string | undefined,
): Result<Q> {
  const uses = query.assignee === '@me' || query.author === '@me';
  if (!uses) return ok(query);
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
  return ok({
    ...query,
    ...(query.assignee === '@me' ? { assignee: login } : {}),
    ...(query.author === '@me' ? { author: login } : {}),
  });
}

/** Issue and pull request numbers are positive safe integers. */
export function checkNumber(n: number): Result<number> {
  if (!Number.isSafeInteger(n) || n <= 0) {
    return integrationFail('InvalidArgument', 'number.invalid', 'Invalid number {n}.', { n });
  }
  return ok(n);
}
