/**
 * `CommitDetailsService`: the commit details panel (F-027, F-054): the full commit, its parents,
 * the refs on it, its signature, changed files and trailers.
 */
import {
  parseIdentity,
  parseTrailers,
  refTarget,
  type Commit,
  type CommitSummary,
  type Diff,
  type DiffOptions,
  type Identity,
  type Oid,
  type Ref,
  type SignatureStatus,
  type Trailer,
} from '@git-averse/domain';
import { ok, type AsyncResult, type CallOptions, type TimerSource } from '@git-averse/kernel';

import { DiffService } from './diff-service.js';
import { scoped } from './internal/call.js';
import { RefsService } from './refs-service.js';
import type { QuerySession } from './session-view.js';
import type { QueryServiceDeps } from './types.js';

/**
 * Everything the details panel shows for one commit. Named `CommitDetailsView` because the
 * session module already exports `CommitDetails` (the cached `Commit` tier).
 */
export interface CommitDetailsView {
  readonly commit: Commit;
  /** The parents' summaries, first parent first. */
  readonly parents: readonly CommitSummary[];
  /** Branches, remote branches and tags pointing at the commit (annotated tags peeled). */
  readonly refs: readonly Ref[];
  /** The signature verification state when the engine reported one. */
  readonly signature?: SignatureStatus;
  /** Files changed against the first parent (all files for a root commit). */
  readonly files: Diff;
  /** The message's trailer block (`Signed-off-by`, `Co-authored-by`, ...). */
  readonly trailers: readonly Trailer[];
  /** Identities of the `Co-authored-by` trailers that parse as `Name <email>`. */
  readonly coAuthors: readonly Identity[];
}

/** Collaborators of {@link CommitDetailsService}. */
export interface CommitDetailsServiceDeps extends QueryServiceDeps {
  readonly refs?: RefsService;
  readonly diffs?: DiffService;
  /** Options of the files summary (default: renames on). */
  readonly diffOptions?: DiffOptions;
}

/**
 * Loads commit details (the lazy tier next to the columnar graph). Commits are cached in the
 * session's `details` LRU (keyed by immutable id), the files summary in its diff cache and the
 * refs through {@link RefsService}.
 */
export class CommitDetailsService {
  readonly #clock: TimerSource | undefined;
  readonly #refs: RefsService;
  readonly #diffs: DiffService;
  readonly #diffOptions: DiffOptions;

  constructor(deps: CommitDetailsServiceDeps = {}) {
    this.#clock = deps.clock;
    this.#refs = deps.refs ?? new RefsService(deps);
    this.#diffs = deps.diffs ?? new DiffService(deps);
    this.#diffOptions = deps.diffOptions ?? { renames: true };
  }

  /**
   * The details of commit `oid`.
   *
   * @returns Err with `NotFound` when `oid` is not a commit of the repository; engine errors;
   *   `Cancelled`/`Timeout`.
   */
  get(session: QuerySession, oid: Oid, o?: CallOptions): AsyncResult<CommitDetailsView> {
    return scoped(o, this.#clock, 'interactive', async (scope) => {
      const commit = await this.#commit(session, oid, scope.options);
      if (!commit.ok) return commit;
      const c = commit.value;
      const [parents, refs, files] = await Promise.all([
        this.#parents(session, c.parents, scope.options),
        this.#refs.list(session, scope.options),
        this.#diffs.summary(session, { kind: 'commit', oid }, this.#diffOptions, scope.options),
      ]);
      if (!parents.ok) return parents;
      if (!refs.ok) return refs;
      if (!files.ok) return files;
      const view = refs.value;
      const onCommit = [...view.local, ...view.remotes.flatMap((g) => g.refs), ...view.tags].filter(
        (r) => refTarget(r) === oid,
      );
      const trailers = c.trailers ?? parseTrailers(c.body).trailers;
      const coAuthors: Identity[] = [];
      for (const t of trailers) {
        if (t.token.toLowerCase() !== 'co-authored-by') continue;
        const id = parseIdentity(t.value);
        if (id.ok) coAuthors.push(id.value);
      }
      return ok({
        commit: c,
        parents: parents.value,
        refs: onCommit,
        ...(c.signature === undefined ? {} : { signature: c.signature }),
        files: files.value,
        trailers,
        coAuthors,
      });
    });
  }

  async #commit(session: QuerySession, oid: Oid, o: CallOptions): AsyncResult<Commit> {
    const cached = session.caches.details.get(oid);
    if (cached !== undefined) return ok(cached);
    const r = await session.engine.log.commit(session.info, oid, o);
    if (r.ok) session.caches.details.set(oid, r.value);
    return r;
  }

  async #parents(
    session: QuerySession,
    parents: readonly Oid[],
    o: CallOptions,
  ): AsyncResult<CommitSummary[]> {
    const missing = parents.filter((p) => session.caches.details.peek(p) === undefined);
    if (missing.length > 0) {
      const loaded = await session.engine.log.commits(session.info, missing, o);
      if (!loaded.ok) return loaded;
      for (const c of loaded.value) session.caches.details.set(c.oid, c);
    }
    const out: CommitSummary[] = [];
    for (const p of parents) {
      const c = session.caches.details.peek(p);
      if (c === undefined) {
        // Evicted between the load and here (tiny cache): read it alone.
        const one = await this.#commit(session, p, o);
        if (!one.ok) return one;
        out.push(summaryOf(one.value));
      } else {
        out.push(summaryOf(c));
      }
    }
    return ok(out);
  }
}

function summaryOf(c: Commit): CommitSummary {
  return { oid: c.oid, parents: c.parents, author: c.author, subject: c.subject };
}
