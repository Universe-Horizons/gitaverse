/**
 * The WIP view (F-127): which repositories of a workspace have uncommitted changes, with the
 * counts a list row needs. Reads `git status` through the shared `StatusService` (cached per
 * generation) on short-lived background sessions.
 */
import type { StatusEntry, WorkingTreeStatus } from '@git-averse/domain';
import {
  AppError,
  err,
  ok,
  type AsyncResult,
  type CallOptions,
  type Result,
} from '@git-averse/kernel';
import type { FileSystemPort } from '@git-averse/ports';

import type { RepositorySession } from '../session/index.js';

import { callOf } from './internal/call.js';
import { clampConcurrency, mapPool } from './internal/pool.js';
import { withSession, type SessionProvider } from './internal/sessions.js';
import type { Workspace, WorkspaceRepo } from './model.js';

/** Status counts and branch information of one repository. */
export interface WipRepo {
  readonly repoId: string;
  readonly path: string;
  readonly name: string;
  readonly head: 'branch' | 'detached' | 'unborn';
  /** Short branch name; `null` for a detached or unborn HEAD without a name. */
  readonly branch: string | null;
  readonly upstream?: { readonly ahead: number; readonly behind: number };
  /** Paths with changes in the index / the work tree (a path may count in both). */
  readonly staged: number;
  readonly unstaged: number;
  readonly untracked: number;
  readonly conflicted: number;
  /** Total changed paths (ignored paths excluded). */
  readonly changed: number;
  /** The status listing was cut at the engine's limit; the counts are lower bounds. */
  readonly truncated: boolean;
  readonly stashCount: number;
  /** A merge, rebase, cherry-pick, revert or bisect is in progress. */
  readonly operation: WorkingTreeStatus['operation']['kind'];
  /** Uncommitted changes, or an unfinished operation. */
  readonly dirty: boolean;
}

/** Why a repository is not in the report. */
export interface WipSkipped {
  readonly repoId: string;
  readonly path: string;
  readonly reason: 'missing' | 'bare';
}

/** A repository whose status could not be read. */
export interface WipFailure {
  readonly repoId: string;
  readonly path: string;
  readonly error: AppError;
}

/** The WIP report of a workspace. */
export interface WipReport {
  /** In workspace order; only dirty repositories unless `includeClean`. */
  readonly repos: readonly WipRepo[];
  readonly skipped: readonly WipSkipped[];
  readonly failures: readonly WipFailure[];
  /** Repositories examined (including clean, skipped and failed ones). */
  readonly examined: number;
}

/** Options of {@link WipService.repos}. */
export interface WipOptions extends CallOptions {
  /** List clean repositories too (default false). */
  readonly includeClean?: boolean;
  /** Repositories read at the same time (default 4, at most 16). */
  readonly concurrency?: number;
  /** Restrict to these repositories. */
  readonly repoIds?: readonly string[];
}

/** Dependencies of {@link WipService}. */
export interface WipServiceDeps {
  readonly workspaces: { get(id: string, o?: CallOptions): AsyncResult<Workspace> };
  readonly sessions: SessionProvider;
  readonly status: {
    get(session: RepositorySession, o?: CallOptions): AsyncResult<WorkingTreeStatus>;
  };
  readonly fs: FileSystemPort;
  readonly concurrency?: number;
}

const headsPrefix = 'refs/heads/';

/** Counts the entries of a status listing. Ignored paths (`!`) are not changes. */
export function countStatus(entries: readonly StatusEntry[]): {
  readonly staged: number;
  readonly unstaged: number;
  readonly untracked: number;
  readonly conflicted: number;
  readonly changed: number;
} {
  let staged = 0;
  let unstaged = 0;
  let untracked = 0;
  let conflicted = 0;
  let changed = 0;
  for (const e of entries) {
    if (e.index === '!' || e.worktree === '!') continue;
    changed++;
    if (e.conflict !== undefined || e.index === 'U' || e.worktree === 'U') {
      conflicted++;
    } else if (e.index === '?' || e.worktree === '?') {
      untracked++;
    } else {
      if (e.index !== '.') staged++;
      if (e.worktree !== '.') unstaged++;
    }
  }
  return { staged, unstaged, untracked, conflicted, changed };
}

/** The row for one repository from its status. */
export function wipRepoOf(repo: WorkspaceRepo, status: WorkingTreeStatus): WipRepo {
  const counts = countStatus(status.entries);
  const ref = status.head.ref;
  return {
    repoId: repo.id,
    path: repo.path,
    name: repo.name,
    head: status.head.kind,
    branch:
      status.head.kind === 'detached' || ref === undefined
        ? null
        : String(ref).startsWith(headsPrefix)
          ? String(ref).slice(headsPrefix.length)
          : String(ref),
    ...(status.upstream === undefined
      ? {}
      : { upstream: { ahead: status.upstream.ahead, behind: status.upstream.behind } }),
    ...counts,
    truncated: status.truncated,
    stashCount: status.stashCount ?? 0,
    operation: status.operation.kind,
    dirty: counts.changed > 0 || status.operation.kind !== 'none',
  };
}

type WipRead =
  | { readonly kind: 'row'; readonly row: WipRepo }
  | { readonly kind: 'skipped'; readonly reason: WipSkipped['reason'] }
  | { readonly kind: 'failed'; readonly error: AppError };

/** Reads the WIP row of one repository on an already open session. */
export async function readWip(
  status: WipServiceDeps['status'],
  session: RepositorySession,
  repo: WorkspaceRepo,
  o?: CallOptions,
): Promise<Result<WipRepo | 'bare'>> {
  if (session.info.isBare) return ok('bare');
  const s = await status.get(session, o);
  if (!s.ok) return s;
  return ok(wipRepoOf(repo, s.value));
}

/** WIP view of a workspace. */
export class WipService {
  readonly #deps: WipServiceDeps;

  constructor(deps: WipServiceDeps) {
    this.#deps = deps;
  }

  /**
   * Reads the status of every repository of the workspace.
   *
   * @returns Ok with the dirty repositories (and failures per repository: one broken repository
   *   never hides the others); Err `NotFound` for an unknown workspace, `Cancelled` / `Timeout`.
   */
  async repos(workspaceId: string, o: WipOptions = {}): AsyncResult<WipReport> {
    const ws = await this.#deps.workspaces.get(workspaceId, o);
    if (!ws.ok) return ws;
    const wanted = o.repoIds === undefined ? undefined : new Set(o.repoIds);
    const repos = ws.value.repos.filter((r) => wanted === undefined || wanted.has(r.id));
    const call = callOf(o, 'background');
    const slots = await mapPool(
      repos,
      clampConcurrency(o.concurrency, this.#deps.concurrency ?? 4),
      (repo) => this.#read(repo, call),
      o.signal,
    );
    if (o.signal?.aborted === true) return err(AppError.cancelled());
    const rows: WipRepo[] = [];
    const skipped: WipSkipped[] = [];
    const failures: WipFailure[] = [];
    repos.forEach((repo, i) => {
      const slot = slots[i];
      if (slot?.ran !== true) return;
      const r = slot.value;
      if (r.kind === 'skipped')
        skipped.push({ repoId: repo.id, path: repo.path, reason: r.reason });
      else if (r.kind === 'failed')
        failures.push({ repoId: repo.id, path: repo.path, error: r.error });
      else if (o.includeClean === true || r.row.dirty) rows.push(r.row);
    });
    return ok({ repos: rows, skipped, failures, examined: repos.length });
  }

  async #read(repo: WorkspaceRepo, call: CallOptions): Promise<WipRead> {
    const st = await this.#deps.fs.stat(repo.path, call);
    if (!st.ok) return { kind: 'failed', error: st.error };
    if (st.value?.kind !== 'directory') return { kind: 'skipped', reason: 'missing' };
    const r = await withSession(
      this.#deps.sessions,
      repo.path,
      { ...call, visibility: 'background' },
      (session) => readWip(this.#deps.status, session, repo, call),
    );
    if (!r.ok) return { kind: 'failed', error: r.error };
    if (r.value === 'bare') return { kind: 'skipped', reason: 'bare' };
    return { kind: 'row', row: r.value };
  }
}
