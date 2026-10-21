/**
 * Local Launchpad (F-126): one inbox of pull requests, issues and work in progress across the
 * repositories of a workspace. Everything is read live from the hosting providers the user has
 * connected and from the local work trees; nothing is stored. A repository that cannot be read
 * (no connected account, rate limit, offline) is reported in `failures` and never hides the
 * items of the others.
 */
import type { WorkingTreeStatus } from '@git-averse/domain';
import { AppError, err, ok, type AsyncResult, type CallOptions } from '@git-averse/kernel';
import type { FileSystemPort } from '@git-averse/ports';

import type {
  HostedIssue,
  HostedIssueQuery,
  HostedPage,
  HostedPrQuery,
  HostedPullRequest,
} from '../integrations/index.js';
import type { RepositorySession } from '../session/index.js';

import { callOf } from './internal/call.js';
import { fail } from './internal/errors.js';
import { clampConcurrency, mapPool } from './internal/pool.js';
import { withSession, type SessionProvider } from './internal/sessions.js';
import type { Workspace, WorkspaceRepo } from './model.js';
import { readWip, type WipRepo } from './wip-service.js';

/** Where an inbox item comes from. */
export type LaunchpadKind = 'pr' | 'issue' | 'wip';

/** Whose items to show. */
export type LaunchpadScope = 'all' | 'mine' | 'assigned' | 'reviewRequested';

/** Fields every item has. */
export interface LaunchpadItemBase {
  /** Stable across refreshes: `pr:<url>`, `issue:<url>`, `wip:<repoId>`. */
  readonly id: string;
  readonly kind: LaunchpadKind;
  readonly repoId: string;
  readonly repoPath: string;
  readonly repoName: string;
  readonly title: string;
  /** Unix seconds; `null` for work in progress (it is current by definition). */
  readonly updatedAt: number | null;
  readonly webUrl: string | null;
}

/** A pull request. */
export interface LaunchpadPullRequest extends LaunchpadItemBase {
  readonly kind: 'pr';
  readonly number: number;
  readonly state: HostedPullRequest['state'];
  readonly draft: boolean;
  readonly author: string;
  readonly headBranch: string;
  readonly baseBranch: string;
  readonly reviewState: HostedPullRequest['reviewState'];
  readonly mergeable: boolean | null;
  readonly labels: readonly string[];
}

/** An issue. */
export interface LaunchpadIssue extends LaunchpadItemBase {
  readonly kind: 'issue';
  readonly number: number;
  readonly key: string;
  readonly state: HostedIssue['state'];
  readonly author: string;
  readonly labels: readonly string[];
  readonly assignees: readonly string[];
}

/** A repository with uncommitted changes. */
export interface LaunchpadWip extends LaunchpadItemBase {
  readonly kind: 'wip';
  readonly wip: WipRepo;
}

/** One inbox item. */
export type LaunchpadItem = LaunchpadPullRequest | LaunchpadIssue | LaunchpadWip;

/** Filters of {@link LaunchpadService.items}. */
export interface LaunchpadFilters {
  /** Default: all three kinds. */
  readonly kinds?: readonly LaunchpadKind[];
  /** Pull requests: author / assignee / requested reviewer is you. Issues: author / assignee. */
  readonly scope?: LaunchpadScope;
  /** Restrict to these repositories. */
  readonly repoIds?: readonly string[];
  /** Case-insensitive text found in the title, repository, labels, branches or `#number`. */
  readonly text?: string;
  /** Default `open`. */
  readonly state?: 'open' | 'all';
  /** Show draft pull requests (default true). */
  readonly drafts?: boolean;
  /** Keep at most this many items (default 500); `truncated` is set when more matched. */
  readonly limit?: number;
}

/** Why a source of a repository was left out without being an error. */
export interface LaunchpadSkipped {
  readonly repoId: string;
  readonly path: string;
  readonly source: 'pr' | 'issue' | 'wip' | 'repo';
  readonly reason: 'notHosted' | 'noTracker' | 'missing' | 'bare' | 'notApplicable';
}

/** A source that failed for one repository. */
export interface LaunchpadFailure {
  readonly repoId: string;
  readonly path: string;
  readonly source: 'pr' | 'issue' | 'wip' | 'repo';
  readonly error: AppError;
}

/** The inbox. */
export interface LaunchpadResult {
  readonly items: readonly LaunchpadItem[];
  readonly skipped: readonly LaunchpadSkipped[];
  readonly failures: readonly LaunchpadFailure[];
  /** Matching items per kind before `limit` (for a status-bar summary). */
  readonly counts: { readonly pr: number; readonly issue: number; readonly wip: number };
  /** More items matched than `limit`, or a provider had more pages than were read. */
  readonly truncated: boolean;
}

/** Call options of {@link LaunchpadService.items}. */
export interface LaunchpadOptions extends CallOptions {
  /** Repositories read at the same time (default 3, at most 16). */
  readonly concurrency?: number;
  /** Pages read per repository and kind (default 2, clamped to 1..20). */
  readonly maxPages?: number;
  /** Items per page (default 50, clamped to 1..100). */
  readonly perPage?: number;
}

/** Dependencies of {@link LaunchpadService}. */
export interface LaunchpadServiceDeps {
  readonly workspaces: { get(id: string, o?: CallOptions): AsyncResult<Workspace> };
  readonly sessions: SessionProvider;
  readonly fs: FileSystemPort;
  readonly pullRequests: {
    list(
      session: RepositorySession,
      query?: HostedPrQuery & { readonly filter?: 'mine' | 'assigned' | 'reviewRequested' },
      o?: CallOptions,
    ): AsyncResult<HostedPage<HostedPullRequest>>;
  };
  readonly issues: {
    list(
      session: RepositorySession,
      query?: HostedIssueQuery,
      o?: CallOptions,
    ): AsyncResult<HostedPage<HostedIssue>>;
  };
  readonly status: {
    get(session: RepositorySession, o?: CallOptions): AsyncResult<WorkingTreeStatus>;
  };
  readonly concurrency?: number;
}

/** Default item limit. */
export const DEFAULT_LAUNCHPAD_LIMIT = 500;

const allKinds: readonly LaunchpadKind[] = ['pr', 'issue', 'wip'];

/** Paging bounds: the inbox must never walk a provider's whole history. */
const MAX_PAGES = 20;
const MAX_PER_PAGE = 100;

/** `pages` and `perPage` of `o`, defaulted and clamped. */
function paging(o: LaunchpadOptions): { readonly pages: number; readonly perPage: number } {
  return {
    pages: clampConcurrency(o.maxPages, 2, MAX_PAGES),
    perPage: clampConcurrency(o.perPage, 50, MAX_PER_PAGE),
  };
}

interface RepoRead {
  readonly items: LaunchpadItem[];
  readonly skipped: LaunchpadSkipped[];
  readonly failures: LaunchpadFailure[];
  truncated: boolean;
}

function classify(e: AppError): LaunchpadSkipped['reason'] | undefined {
  const reason = e.details['reason'];
  if (e.code === 'NotFound' && (reason === 'noHostedRemote' || reason === 'unknownProvider')) {
    return 'notHosted';
  }
  if (e.code === 'PreconditionFailed' && reason === 'noTracker') return 'noTracker';
  return undefined;
}

/** Normalised text for case-insensitive matching. */
function fold(s: string): string {
  return s.normalize('NFKC').toLowerCase();
}

/** Whether `item` contains the folded `needle`. */
export function matchesText(item: LaunchpadItem, needle: string): boolean {
  const hay: string[] = [item.title, item.repoName];
  if (item.kind === 'pr') {
    hay.push(
      `#${String(item.number)}`,
      item.headBranch,
      item.baseBranch,
      item.author,
      ...item.labels,
    );
  } else if (item.kind === 'issue') {
    hay.push(`#${String(item.number)}`, item.key, item.author, ...item.labels, ...item.assignees);
  } else if (item.wip.branch !== null) {
    hay.push(item.wip.branch);
  }
  return hay.some((h) => fold(h).includes(needle));
}

/** Orders items: work in progress first (workspace order), then newest update first. */
export function compareItems(a: LaunchpadItem, b: LaunchpadItem): number {
  if (a.kind === 'wip' || b.kind === 'wip') {
    if (a.kind !== b.kind) return a.kind === 'wip' ? -1 : 1;
    return 0;
  }
  const d = (b.updatedAt ?? 0) - (a.updatedAt ?? 0);
  if (d !== 0) return d;
  return a.id < b.id ? -1 : a.id > b.id ? 1 : 0;
}

/** Aggregates pull requests, issues and WIP of a workspace. */
export class LaunchpadService {
  readonly #deps: LaunchpadServiceDeps;

  constructor(deps: LaunchpadServiceDeps) {
    this.#deps = deps;
  }

  /**
   * The inbox of `workspaceId`.
   *
   * - Items that several repositories of the workspace share (two clones of one hosted
   *   repository) appear once, under the first repository.
   * - `scope: 'reviewRequested'` has no meaning for issues: they are left out (`notApplicable`).
   *
   * @returns Err `NotFound` for an unknown workspace, `InvalidArgument` for bad filters,
   *   `Cancelled` / `Timeout`; per-repository problems are in `failures` / `skipped`.
   */
  async items(
    workspaceId: string,
    filters: LaunchpadFilters = {},
    o: LaunchpadOptions = {},
  ): AsyncResult<LaunchpadResult> {
    const limit = filters.limit ?? DEFAULT_LAUNCHPAD_LIMIT;
    if (!Number.isSafeInteger(limit) || limit < 1) {
      return err(fail('InvalidArgument', 'launchpad.limit', 'The item limit must be at least 1.'));
    }
    const kinds = new Set(filters.kinds ?? allKinds);
    for (const k of kinds) {
      if (!allKinds.includes(k)) {
        return err(
          fail('InvalidArgument', 'launchpad.kind', 'Unknown item kind {kind}.', {
            kind: k,
          }),
        );
      }
    }
    const ws = await this.#deps.workspaces.get(workspaceId, o);
    if (!ws.ok) return ws;
    const wanted = filters.repoIds === undefined ? undefined : new Set(filters.repoIds);
    const repos = ws.value.repos.filter((r) => wanted === undefined || wanted.has(r.id));
    const call = callOf(o, 'background');
    const slots = await mapPool(
      repos,
      clampConcurrency(o.concurrency, this.#deps.concurrency ?? 3),
      (repo) => this.#readRepo(repo, kinds, filters, o, call),
      o.signal,
    );
    if (o.signal?.aborted === true) return err(AppError.cancelled());

    const all: LaunchpadItem[] = [];
    const skipped: LaunchpadSkipped[] = [];
    const failures: LaunchpadFailure[] = [];
    let truncated = false;
    const seen = new Set<string>();
    for (const slot of slots) {
      if (!slot.ran) continue;
      const r = slot.value;
      skipped.push(...r.skipped);
      failures.push(...r.failures);
      truncated ||= r.truncated;
      for (const item of r.items) {
        if (seen.has(item.id)) continue;
        seen.add(item.id);
        all.push(item);
      }
    }
    const needle = filters.text === undefined ? '' : fold(filters.text.trim());
    const drafts = filters.drafts ?? true;
    const matching = all
      .filter((i) => needle === '' || matchesText(i, needle))
      .filter((i) => drafts || i.kind !== 'pr' || !i.draft);
    // Array.prototype.sort is stable: equal items keep workspace order.
    matching.sort(compareItems);
    const counts = {
      pr: matching.filter((i) => i.kind === 'pr').length,
      issue: matching.filter((i) => i.kind === 'issue').length,
      wip: matching.filter((i) => i.kind === 'wip').length,
    };
    return ok({
      items: matching.slice(0, limit),
      skipped,
      failures,
      counts,
      truncated: truncated || matching.length > limit,
    });
  }

  async #readRepo(
    repo: WorkspaceRepo,
    kinds: ReadonlySet<LaunchpadKind>,
    filters: LaunchpadFilters,
    o: LaunchpadOptions,
    call: CallOptions,
  ): Promise<RepoRead> {
    const out: RepoRead = { items: [], skipped: [], failures: [], truncated: false };
    const stat = await this.#deps.fs.stat(repo.path, call);
    if (!stat.ok) {
      out.failures.push({ repoId: repo.id, path: repo.path, source: 'repo', error: stat.error });
      return out;
    }
    if (stat.value?.kind !== 'directory') {
      out.skipped.push({ repoId: repo.id, path: repo.path, source: 'repo', reason: 'missing' });
      return out;
    }
    const base = { repoId: repo.id, repoPath: repo.path, repoName: repo.name };
    const opened = await withSession(
      this.#deps.sessions,
      repo.path,
      { ...call, visibility: 'background' },
      async (session) => {
        const fail1 = (source: LaunchpadFailure['source'], error: AppError): void => {
          const reason = classify(error);
          if (reason === undefined)
            out.failures.push({ repoId: repo.id, path: repo.path, source, error });
          else out.skipped.push({ repoId: repo.id, path: repo.path, source, reason });
        };
        const tasks: Promise<void>[] = [];
        if (kinds.has('wip')) {
          tasks.push(
            (async () => {
              const w = await readWip(this.#deps.status, session, repo, call);
              if (!w.ok) {
                fail1('wip', w.error);
                return;
              }
              if (w.value === 'bare') {
                out.skipped.push({
                  repoId: repo.id,
                  path: repo.path,
                  source: 'wip',
                  reason: 'bare',
                });
              } else if (w.value.dirty) {
                out.items.push({
                  ...base,
                  id: `wip:${repo.id}`,
                  kind: 'wip',
                  title: w.value.branch ?? repo.name,
                  updatedAt: null,
                  webUrl: null,
                  wip: w.value,
                });
              }
            })(),
          );
        }
        if (kinds.has('pr')) tasks.push(this.#prs(session, base, filters, o, call, out, fail1));
        if (kinds.has('issue'))
          tasks.push(this.#issues(session, base, filters, o, call, out, fail1));
        await Promise.all(tasks);
        return ok(undefined);
      },
    );
    if (!opened.ok) {
      out.failures.push({ repoId: repo.id, path: repo.path, source: 'repo', error: opened.error });
    }
    return out;
  }

  async #prs(
    session: RepositorySession,
    base: { repoId: string; repoPath: string; repoName: string },
    filters: LaunchpadFilters,
    o: LaunchpadOptions,
    call: CallOptions,
    out: RepoRead,
    onError: (source: LaunchpadFailure['source'], e: AppError) => void,
  ): Promise<void> {
    const scope = filters.scope ?? 'all';
    const query: HostedPrQuery & { filter?: 'mine' | 'assigned' | 'reviewRequested' } = {
      state: filters.state ?? 'open',
      perPage: paging(o).perPage,
      ...(scope === 'all' ? {} : { filter: scope }),
    };
    let cursor: string | undefined;
    for (let page = 0, pages = paging(o).pages; page < pages; page++) {
      const r = await this.#deps.pullRequests.list(
        session,
        cursor === undefined ? query : { ...query, cursor },
        call,
      );
      if (!r.ok) {
        onError('pr', r.error);
        return;
      }
      for (const pr of r.value.items) {
        out.items.push({
          ...base,
          id: `pr:${pr.webUrl}`,
          kind: 'pr',
          title: pr.title,
          updatedAt: pr.updatedAt,
          webUrl: pr.webUrl,
          number: pr.number,
          state: pr.state,
          draft: pr.draft,
          author: pr.author.login,
          headBranch: pr.head.ref,
          baseBranch: pr.base.ref,
          reviewState: pr.reviewState,
          mergeable: pr.mergeable,
          labels: pr.labels,
        });
      }
      if (r.value.nextCursor === null) return;
      cursor = r.value.nextCursor;
    }
    out.truncated = true;
  }

  async #issues(
    session: RepositorySession,
    base: { repoId: string; repoPath: string; repoName: string },
    filters: LaunchpadFilters,
    o: LaunchpadOptions,
    call: CallOptions,
    out: RepoRead,
    onError: (source: LaunchpadFailure['source'], e: AppError) => void,
  ): Promise<void> {
    const scope = filters.scope ?? 'all';
    if (scope === 'reviewRequested') {
      out.skipped.push({
        repoId: base.repoId,
        path: base.repoPath,
        source: 'issue',
        reason: 'notApplicable',
      });
      return;
    }
    const query: HostedIssueQuery = {
      state: filters.state ?? 'open',
      perPage: paging(o).perPage,
      ...(scope === 'mine' ? { author: '@me' } : {}),
      ...(scope === 'assigned' ? { assignee: '@me' } : {}),
    };
    let cursor: string | undefined;
    for (let page = 0, pages = paging(o).pages; page < pages; page++) {
      const r = await this.#deps.issues.list(
        session,
        cursor === undefined ? query : { ...query, cursor },
        call,
      );
      if (!r.ok) {
        onError('issue', r.error);
        return;
      }
      for (const issue of r.value.items) {
        out.items.push({
          ...base,
          id: `issue:${issue.webUrl}`,
          kind: 'issue',
          title: issue.title,
          updatedAt: issue.updatedAt,
          webUrl: issue.webUrl,
          number: issue.number,
          key: issue.key,
          state: issue.state,
          author: issue.author.login,
          labels: issue.labels,
          assignees: issue.assignees.map((a) => a.login),
        });
      }
      if (r.value.nextCursor === null) return;
      cursor = r.value.nextCursor;
    }
    out.truncated = true;
  }
}
