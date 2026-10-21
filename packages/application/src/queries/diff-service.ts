/**
 * `DiffService`: two-phase diffs (file list, then hunks per file) with word-level intraline
 * changes (F-010, F-032, F-035).
 */
import {
  intralineDiff,
  parseRevspec,
  type Diff,
  type DiffLine,
  type DiffOptions,
  type FileDiff,
  type FileDiffSummary,
  type Generations,
  type IntralinePair,
  type Oid,
  type RepoRelativePath,
  type Revspec,
} from '@git-averse/domain';
import {
  assertNever,
  ok,
  type AsyncResult,
  type CallOptions,
  type Result,
  type TimerSource,
} from '@git-averse/kernel';
import type { DiffSpec } from '@git-averse/ports';

import { liveCacheKeyPrefix } from '../session/index.js';

import { invalidArgument, scoped, stableKey } from './internal/call.js';
import type { QuerySession } from './session-view.js';
import type { QueryServiceDeps } from './types.js';

/** Options of {@link DiffService.file}. */
export interface FileDiffRequestOptions extends DiffOptions {
  /** Compute word-level changes of paired deleted/added lines (default true). */
  readonly intraline?: boolean;
}

/**
 * A file diff with word-level changes. `words` indexes the concatenation of every hunk's
 * `lines` (hunk 0's lines first); pairs never cross a hunk. Absent for binary files, when
 * `intraline` is false, and for hunks above {@link maxIntralineHunkLines} lines.
 */
export type FileDiffView = FileDiff & { readonly words?: readonly IntralinePair[] };

/** Options of {@link DiffService.combinedSummary}. */
export interface CombinedSummaryOptions extends DiffOptions {
  /** Also include the uncommitted changes (HEAD → worktree), e.g. a selection with the WIP row. */
  readonly includeWip: boolean;
}

/** Hunks with more lines than this get no intraline pairs (bounded work per request). */
export const maxIntralineHunkLines = 2000;

/** A spec whose object ids are resolved, with the cache key it may be stored under. */
interface PlannedSpec {
  readonly spec: DiffSpec;
  /** `undefined`: not cacheable (stash entries shift when stashes are pushed). */
  readonly key: string | undefined;
  readonly live: boolean;
}

function asRevspec(oid: Oid): Result<Revspec> {
  return parseRevspec(oid);
}

/**
 * Diff reads over a session (Facade).
 *
 * - Diffs between commits are keyed by object ids (a `range` is resolved to ids under a
 *   snapshot read first) and cached in `SessionCaches.diffs` for the session's lifetime.
 * - Index and worktree diffs run as working-tree reads (preempted by writes, re-run after) and
 *   are cached under `live:` keys that also carry the `head`/`index`/`worktree` generations, so a
 *   stale entry is never served and the session drops them when those areas change.
 * - `file` adds intraline (word diff) pairs for each block of deleted lines followed by added
 *   lines.
 */
export class DiffService {
  readonly #clock: TimerSource | undefined;

  constructor(deps: QueryServiceDeps = {}) {
    this.#clock = deps.clock;
  }

  /**
   * The files of a diff, without hunks.
   *
   * @returns Err with `UnknownRevision` for a missing commit or stash, `Unsupported` for a
   *   worktree diff in a bare repository, engine errors, `Cancelled`/`Timeout`.
   */
  summary(
    session: QuerySession,
    spec: DiffSpec,
    opts: DiffOptions,
    o?: CallOptions,
  ): AsyncResult<Diff> {
    return scoped(o, this.#clock, 'interactive', async (scope) => {
      const plan = await this.#plan(session, spec, scope.options);
      if (!plan.ok) return plan;
      const { spec: resolved, key, live } = plan.value;
      const cacheKey = key === undefined ? undefined : `summary:${key}:${stableKey(opts)}`;
      const cached = cacheKey === undefined ? undefined : session.caches.diffs.get(cacheKey);
      if (cached !== undefined && !('hunks' in cached)) return ok(cached);
      const seen = session.generations.current();
      const read = (signal?: AbortSignal): AsyncResult<Diff> =>
        session.engine.diff.summary(
          session.info,
          resolved,
          opts,
          withSignal(scope.options, signal),
        );
      const r = live
        ? await session.lock.worktreeRead((s) => read(s), scope.options)
        : await read(scope.signal);
      if (!r.ok) return r;
      this.#store(session, cacheKey, r.value, live, seen);
      return r;
    });
  }

  /**
   * One file of a diff with its hunks (byte-capped by `opts.maxBytes`, reported as
   * `truncated`) and intraline pairs.
   *
   * @returns Err with `NotFound` when `path` is not part of the diff; see {@link summary}.
   */
  file(
    session: QuerySession,
    spec: DiffSpec,
    path: RepoRelativePath,
    opts: FileDiffRequestOptions,
    o?: CallOptions,
  ): AsyncResult<FileDiffView> {
    return scoped(o, this.#clock, 'interactive', async (scope) => {
      const plan = await this.#plan(session, spec, scope.options);
      if (!plan.ok) return plan;
      const { spec: resolved, key, live } = plan.value;
      const { intraline = true, ...diffOpts } = opts;
      const cacheKey =
        key === undefined
          ? undefined
          : `file:${key}:${String(intraline)}:${stableKey(diffOpts)}:${path}`;
      const cached = cacheKey === undefined ? undefined : session.caches.diffs.get(cacheKey);
      if (cached !== undefined && 'hunks' in cached) return ok(cached);
      const seen = session.generations.current();
      const read = (signal?: AbortSignal): AsyncResult<FileDiff> =>
        session.engine.diff.file(
          session.info,
          resolved,
          path,
          diffOpts,
          withSignal(scope.options, signal),
        );
      const r = live
        ? await session.lock.worktreeRead((s) => read(s), scope.options)
        : await read(scope.signal);
      if (!r.ok) return r;
      const view = intraline ? withWords(r.value) : r.value;
      this.#store(session, cacheKey, view, live, seen);
      return ok(view);
    });
  }

  /**
   * The union of the files changed by `oids` (each against its first parent; the first
   * occurrence of a path wins), plus the uncommitted changes when `includeWip` (paths already
   * listed keep the commit's entry), sorted by path.
   *
   * @returns Err with `InvalidArgument` for an empty selection without WIP; see {@link summary}.
   */
  combinedSummary(
    session: QuerySession,
    oids: readonly Oid[],
    opts: CombinedSummaryOptions,
    o?: CallOptions,
  ): AsyncResult<Diff> {
    return scoped(o, this.#clock, 'interactive', async (scope) => {
      const { includeWip, ...diffOpts } = opts;
      const unique = [...new Set(oids)];
      if (unique.length === 0 && !includeWip) {
        return invalidArgument(
          'error.diff.emptySelection',
          'Select at least one commit to compare.',
        );
      }
      const [commits, wip] = await Promise.all([
        unique.length === 0
          ? Promise.resolve(ok<Diff>({ files: [], truncated: false }))
          : session.engine.diff.combinedSummary(session.info, unique, diffOpts, scope.options),
        includeWip && !session.info.isBare
          ? this.summary(session, { kind: 'head' }, diffOpts, scope.options)
          : Promise.resolve(ok<Diff>({ files: [], truncated: false })),
      ]);
      if (!commits.ok) return commits;
      if (!wip.ok) return wip;
      const byPath = new Map<string, FileDiffSummary>();
      for (const f of commits.value.files) if (!byPath.has(f.path)) byPath.set(f.path, f);
      for (const f of wip.value.files) if (!byPath.has(f.path)) byPath.set(f.path, f);
      const files = [...byPath.values()].sort((a, b) =>
        a.path < b.path ? -1 : a.path > b.path ? 1 : 0,
      );
      return ok({ files, truncated: commits.value.truncated || wip.value.truncated });
    });
  }

  async #plan(session: QuerySession, spec: DiffSpec, o: CallOptions): AsyncResult<PlannedSpec> {
    const live = (base: string): PlannedSpec => {
      const g = session.generations.current();
      const gens = `${String(g.head)}.${String(g.index)}.${String(g.worktree)}`;
      return { spec, key: `${liveCacheKeyPrefix}${base}:${gens}`, live: true };
    };
    switch (spec.kind) {
      case 'worktree':
      case 'index':
      case 'head':
        return ok(live(spec.kind));
      case 'commitVsWorktree':
        return ok(live(`${spec.kind}:${spec.oid}`));
      case 'commit': {
        const parent = spec.parent ?? 'first';
        return ok({ spec, key: `commit:${spec.oid}:${parent}`, live: false });
      }
      case 'stash':
        return ok({ spec, key: undefined, live: false });
      case 'range': {
        const resolved = await session.lock.snapshotRead(async (signal) => {
          const opts = { ...o, signal };
          const [from, to] = await Promise.all([
            session.engine.log.revParse(session.info, spec.from, opts),
            session.engine.log.revParse(session.info, spec.to, opts),
          ]);
          if (!from.ok) return from;
          if (!to.ok) return to;
          return ok({ from: from.value, to: to.value });
        }, o);
        if (!resolved.ok) return resolved;
        const from = asRevspec(resolved.value.from);
        const to = asRevspec(resolved.value.to);
        if (!from.ok) return from;
        if (!to.ok) return to;
        return ok({
          spec: { kind: 'range', from: from.value, to: to.value },
          key: `range:${resolved.value.from}..${resolved.value.to}`,
          live: false,
        });
      }
      default:
        return assertNever(spec);
    }
  }

  #store(
    session: QuerySession,
    key: string | undefined,
    value: Diff | FileDiff,
    live: boolean,
    seen: Generations,
  ): void {
    if (key === undefined) return;
    // A live read that raced with an index/worktree change is not stored.
    if (live && session.generations.changedSince(seen, ['head', 'index', 'worktree'])) return;
    session.caches.diffs.set(key, value);
  }
}

/** `o` with `signal` (the lock's, which follows the caller's) when one is given. */
function withSignal(o: CallOptions, signal: AbortSignal | undefined): CallOptions {
  return signal === undefined ? o : { ...o, signal };
}

/** The file diff with intraline pairs (indices into the concatenated hunk lines). */
export function withWords(diff: FileDiff): FileDiffView {
  if (diff.binary) return diff;
  const words: IntralinePair[] = [];
  let offset = 0;
  for (const hunk of diff.hunks) {
    const lines: readonly DiffLine[] = hunk.lines;
    if (lines.length <= maxIntralineHunkLines) {
      for (const p of intralineDiff(lines)) {
        words.push({ ...p, delIndex: p.delIndex + offset, addIndex: p.addIndex + offset });
      }
    }
    offset += lines.length;
  }
  return { ...diff, words };
}
