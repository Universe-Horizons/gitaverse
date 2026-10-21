/**
 * Bulk actions over the repositories of a workspace (F-030): fetch, pull, open. Work runs
 * through a bounded pool (default 3 repositories at a time) at background priority, on
 * background-visibility sessions that are closed again afterwards, so a workspace of hundreds of
 * repositories neither floods the process scheduler nor the resource governor's budgets. One
 * repository failing never stops the others.
 */
import {
  AppError,
  err,
  ok,
  type AsyncResult,
  type CallOptions,
  type Result,
} from '@git-averse/kernel';
import type { ClockPort, FileSystemPort } from '@git-averse/ports';

import type { CommandResult } from '../commands/index.js';
import type {
  FetchCallOptions,
  FetchOutcome,
  FetchRequest,
  PullRequest,
  PullResult,
} from '../remote/index.js';
import type { RepositorySession } from '../session/index.js';

import { callOf } from './internal/call.js';
import { fail } from './internal/errors.js';
import { clampConcurrency, mapPool } from './internal/pool.js';
import { withSession, type SessionProvider } from './internal/sessions.js';
import type { Workspace, WorkspaceRepo } from './model.js';

/** The bulk actions. */
export type BulkAction = 'fetch' | 'pull' | 'open';

/** What happened to one repository. */
export type BulkItemStatus = 'ok' | 'failed' | 'skipped' | 'cancelled';

/** Why a repository was skipped. */
export type BulkSkipReason = 'missing' | 'bare' | 'detachedHead' | 'noUpstream' | 'unbornBranch';

/** The result for one repository. */
export interface BulkItem {
  readonly repoId: string;
  readonly path: string;
  readonly status: BulkItemStatus;
  readonly reason?: BulkSkipReason;
  /** Set for `failed`. */
  readonly error?: AppError;
  /** `pull`: the pull status (`upToDate`, `fastForward`, `merged`, `rebased`, `conflicts`). */
  readonly outcome?: string;
  /** `fetch` / `pull`: how many refs the fetch changed. */
  readonly updates?: number;
  /** `open`: the id of the session. */
  readonly sessionId?: string;
  readonly durationMs: number;
}

/** Tally of a bulk run. `conflicts` counts pulls that stopped with conflicts (also `ok`). */
export interface BulkSummary {
  readonly ok: number;
  readonly failed: number;
  readonly skipped: number;
  readonly cancelled: number;
  readonly conflicts: number;
}

/** The result of a bulk run, one item per selected repository in workspace order. */
export interface BulkResult {
  readonly action: BulkAction;
  readonly workspaceId: string;
  readonly items: readonly BulkItem[];
  readonly summary: BulkSummary;
  /** The run was aborted: unfinished repositories are `cancelled`. */
  readonly cancelled: boolean;
}

/** Progress notification of a bulk run. */
export interface BulkProgress {
  readonly action: BulkAction;
  readonly workspaceId: string;
  readonly repoId: string;
  readonly path: string;
  readonly state: 'started' | 'finished';
  /** Set when `state` is `finished`. */
  readonly status?: BulkItemStatus;
  /** Repositories finished so far / selected in total. */
  readonly done: number;
  readonly total: number;
}

/** Options of a bulk run. `timeoutMs` applies to each repository, not to the whole run. */
export interface BulkOptions extends CallOptions {
  /** Restrict the run to these repositories (workspace order is kept). */
  readonly repoIds?: readonly string[];
  /** Repositories processed at the same time (default 3, at most 16). */
  readonly concurrency?: number;
  /** Fetch parameters (remotes, prune, tags, ...). */
  readonly fetch?: FetchRequest;
  /** Pull parameters (mode, autostash). */
  readonly pull?: PullRequest;
  /** Journal fetches as undoable entries (default false: dozens of entries help nobody). */
  readonly record?: boolean;
  /** Keep the sessions this run opened (`open` always does). */
  readonly keepOpen?: boolean;
  readonly onProgress?: (e: BulkProgress) => void;
}

/** What a bulk run needs. */
export interface BulkDeps {
  readonly sessions: SessionProvider;
  readonly fs: FileSystemPort;
  readonly clock: ClockPort;
  readonly fetch?: {
    fetch(
      session: RepositorySession,
      req?: FetchRequest,
      o?: FetchCallOptions,
    ): AsyncResult<FetchOutcome>;
  };
  readonly pull?: {
    pull(
      session: RepositorySession,
      req?: PullRequest,
      o?: CallOptions,
    ): AsyncResult<CommandResult<PullResult>>;
  };
  /** Default concurrency (3). */
  readonly concurrency?: number;
}

/** Default number of repositories processed at once. */
export const DEFAULT_BULK_CONCURRENCY = 3;

interface Outcome {
  readonly status: BulkItemStatus;
  readonly reason?: BulkSkipReason;
  readonly error?: AppError;
  readonly outcome?: string;
  readonly updates?: number;
  readonly sessionId?: string;
}

function detailReason(e: AppError): unknown {
  return e.details['reason'];
}

/** Maps a pull error to a skip reason when it only means "nothing to pull here". */
function pullSkip(e: AppError): BulkSkipReason | undefined {
  if (e.code === 'DetachedHead') return 'detachedHead';
  if (e.code === 'PreconditionFailed') {
    const r = detailReason(e);
    if (r === 'noUpstream') return 'noUpstream';
    if (r === 'unbornBranch') return 'unbornBranch';
  }
  return undefined;
}

function failed(error: AppError): Outcome {
  return error.code === 'Cancelled' ? { status: 'cancelled', error } : { status: 'failed', error };
}

/**
 * Runs `action` over the repositories of `workspace`.
 *
 * @returns Ok with one item per selected repository (failures are items, not errors), also when
 *   the run was aborted midway (`cancelled: true`); Err `Cancelled` when aborted before any
 *   repository started, `Unsupported` when the service for `action` was not provided,
 *   `InvalidArgument` for unknown `repoIds`.
 */
export async function runBulk(
  deps: BulkDeps,
  workspace: Workspace,
  action: BulkAction,
  o: BulkOptions = {},
): AsyncResult<BulkResult> {
  if (action === 'fetch' && deps.fetch === undefined) return err(unsupported(action));
  if (action === 'pull' && deps.pull === undefined) return err(unsupported(action));
  let repos: readonly WorkspaceRepo[] = workspace.repos;
  if (o.repoIds !== undefined) {
    const wanted = new Set(o.repoIds);
    const known = new Set(repos.map((r) => r.id));
    for (const id of wanted) {
      if (!known.has(id)) {
        return err(
          fail('InvalidArgument', 'bulk.unknownRepo', 'The workspace has no repository {id}.', {
            id,
          }),
        );
      }
    }
    repos = repos.filter((r) => wanted.has(r.id));
  }
  const isAborted = (): boolean => o.signal?.aborted === true;
  if (isAborted()) return err(AppError.cancelled());
  const total = repos.length;
  let done = 0;
  const progress = (
    repo: WorkspaceRepo,
    state: BulkProgress['state'],
    status?: BulkItemStatus,
  ): void => {
    if (o.onProgress === undefined) return;
    try {
      o.onProgress({
        action,
        workspaceId: workspace.id,
        repoId: repo.id,
        path: repo.path,
        state,
        ...(status === undefined ? {} : { status }),
        done,
        total,
      });
    } catch {
      // A throwing listener must not break the run.
    }
  };
  const limit = clampConcurrency(o.concurrency, deps.concurrency ?? DEFAULT_BULK_CONCURRENCY);
  const slots = await mapPool(
    repos,
    limit,
    async (repo): Promise<BulkItem> => {
      progress(repo, 'started');
      const t0 = deps.clock.monotonic();
      const outcome = await runOne(deps, action, repo, o);
      done++;
      const item: BulkItem = {
        repoId: repo.id,
        path: repo.path,
        ...outcome,
        durationMs: Math.max(0, deps.clock.monotonic() - t0),
      };
      progress(repo, 'finished', item.status);
      return item;
    },
    o.signal,
  );
  const items: BulkItem[] = repos.map((repo, i) => {
    const slot = slots[i];
    if (slot?.ran === true) return slot.value;
    return { repoId: repo.id, path: repo.path, status: 'cancelled', durationMs: 0 };
  });
  if (items.length > 0 && items.every((i) => i.status === 'cancelled') && isAborted()) {
    return err(AppError.cancelled());
  }
  const summary: BulkSummary = {
    ok: count(items, 'ok'),
    failed: count(items, 'failed'),
    skipped: count(items, 'skipped'),
    cancelled: count(items, 'cancelled'),
    conflicts: items.filter((i) => i.outcome === 'conflicts').length,
  };
  return ok({
    action,
    workspaceId: workspace.id,
    items,
    summary,
    cancelled: isAborted() || summary.cancelled > 0,
  });
}

const count = (items: readonly BulkItem[], s: BulkItemStatus): number =>
  items.filter((i) => i.status === s).length;

function unsupported(action: BulkAction): AppError {
  return fail('Unsupported', 'bulk.unsupported', 'The {action} service is not available.', {
    action,
  });
}

async function runOne(
  deps: BulkDeps,
  action: BulkAction,
  repo: WorkspaceRepo,
  o: BulkOptions,
): Promise<Outcome> {
  const stat = await deps.fs.stat(repo.path, callOf(o));
  if (!stat.ok) return failed(stat.error);
  if (stat.value?.kind !== 'directory') return { status: 'skipped', reason: 'missing' };
  if (o.signal?.aborted === true) return { status: 'cancelled' };
  const callOptions = callOf(o, 'background');
  const opened = await withSession(
    deps.sessions,
    repo.path,
    {
      ...callOptions,
      visibility: action === 'open' ? 'hidden' : 'background',
      keepOpen: action === 'open' || o.keepOpen === true,
    },
    async (session): Promise<Result<Outcome>> => {
      if (action === 'open') return ok({ status: 'ok', sessionId: session.id });
      if (action === 'fetch') return ok(await fetchOne(deps, session, callOptions, o));
      return ok(await pullOne(deps, session, callOptions, o));
    },
  );
  if (!opened.ok) return failed(opened.error);
  return opened.value;
}

async function fetchOne(
  deps: BulkDeps,
  session: RepositorySession,
  call: CallOptions,
  o: BulkOptions,
): Promise<Outcome> {
  const fetcher = deps.fetch;
  if (fetcher === undefined) return failed(unsupported('fetch'));
  const r = await fetcher.fetch(session, o.fetch ?? {}, { ...call, record: o.record === true });
  if (!r.ok) return failed(r.error);
  return { status: 'ok', updates: r.value.updates.length };
}

async function pullOne(
  deps: BulkDeps,
  session: RepositorySession,
  call: CallOptions,
  o: BulkOptions,
): Promise<Outcome> {
  const puller = deps.pull;
  if (puller === undefined) return failed(unsupported('pull'));
  if (session.info.isBare) return { status: 'skipped', reason: 'bare' };
  const r = await puller.pull(session, o.pull ?? {}, call);
  if (!r.ok) {
    const reason = pullSkip(r.error);
    return reason === undefined ? failed(r.error) : { status: 'skipped', reason };
  }
  return { status: 'ok', outcome: r.value.value.status, updates: r.value.value.fetched.length };
}
