/**
 * History reads of the rewrite commands: the commits of a range in replay order, and the
 * "rewrites published commits" warning (F-044 applied to rebases).
 */
import type { CommitSummary, Oid, RepositoryInfo, Revspec } from '@git-averse/domain';
import { AppError, err, ok, type AsyncResult, type CallOptions } from '@git-averse/kernel';
import type { CommitLogPort } from '@git-averse/ports';

import type { Warning } from '../../commands/index.js';
import type { PublishedStateService, QuerySession } from '../../queries/index.js';

import { isAbort, rewriteFail, warning } from './support.js';

/** Most commits a range read accepts (a rebase plan of more is refused). */
export const maxRangeCommits = 10_000;

/** A range read: the commits and whether the cap cut it. */
export interface RangeCommits {
  /** Oldest first, parents before children (topological). */
  readonly commits: readonly CommitSummary[];
  /** True when more than `limit` commits matched (only the newest were read). */
  readonly truncated: boolean;
}

/**
 * The commits of `range` (a `<base>..<tip>` or a single tip for everything reachable), oldest
 * first in topological order (ties keep git's order).
 */
export async function rangeCommits(
  log: Pick<CommitLogPort, 'search'>,
  repo: RepositoryInfo,
  range: Revspec,
  limit: number,
  o?: CallOptions,
): AsyncResult<RangeCommits> {
  const stream = log.search(repo, { refs: [range], limit: limit + 1 }, o);
  const newestFirst: CommitSummary[] = [];
  for await (const c of stream) {
    if (newestFirst.length > limit) {
      stream.cancel();
      break;
    }
    newestFirst.push(c);
  }
  const done = await stream.completion;
  const truncated = newestFirst.length > limit;
  if (!done.ok && !truncated) return done;
  if (o?.signal?.aborted === true) return err(AppError.cancelled());
  return ok({ commits: topoOldestFirst(newestFirst.slice(0, limit)), truncated });
}

/**
 * Orders commits parents-first (Kahn's algorithm over the parent edges inside the set); among
 * commits that are ready at the same time the older position in `newestFirst` comes first.
 */
export function topoOldestFirst(newestFirst: readonly CommitSummary[]): CommitSummary[] {
  const index = new Map<Oid, number>();
  newestFirst.forEach((c, i) => index.set(c.oid, i));
  const pending = new Map<Oid, number>();
  const children = new Map<Oid, Oid[]>();
  for (const c of newestFirst) {
    const inside = [...new Set(c.parents)].filter((p) => index.has(p));
    pending.set(c.oid, inside.length);
    for (const p of inside) {
      const list = children.get(p);
      if (list === undefined) children.set(p, [c.oid]);
      else list.push(c.oid);
    }
  }
  // Ready commits in a max-heap on their position in `newestFirst`, so the one latest there (the
  // oldest) is taken first: O(n log n) also for wide histories.
  const heap: number[] = [];
  const push = (i: number): void => {
    heap.push(i);
    let k = heap.length - 1;
    while (k > 0) {
      const parent = (k - 1) >> 1;
      const a = heap[parent] ?? 0;
      const b = heap[k] ?? 0;
      if (a >= b) break;
      heap[parent] = b;
      heap[k] = a;
      k = parent;
    }
  };
  const pop = (): number | undefined => {
    const top = heap[0];
    const last = heap.pop();
    if (heap.length > 0 && last !== undefined) {
      heap[0] = last;
      let k = 0;
      for (;;) {
        const l = 2 * k + 1;
        const r = l + 1;
        let m = k;
        if (l < heap.length && (heap[l] ?? 0) > (heap[m] ?? 0)) m = l;
        if (r < heap.length && (heap[r] ?? 0) > (heap[m] ?? 0)) m = r;
        if (m === k) break;
        const t = heap[k] ?? 0;
        heap[k] = heap[m] ?? 0;
        heap[m] = t;
        k = m;
      }
    }
    return top;
  };
  newestFirst.forEach((c, i) => {
    if (pending.get(c.oid) === 0) push(i);
  });
  const out: CommitSummary[] = [];
  for (let i = pop(); i !== undefined; i = pop()) {
    const c = newestFirst[i];
    if (c === undefined) continue;
    out.push(c);
    for (const child of children.get(c.oid) ?? []) {
      const left = (pending.get(child) ?? 0) - 1;
      pending.set(child, left);
      if (left === 0) push(index.get(child) ?? 0);
    }
  }
  return out;
}

/** Commits of the set none of whose parents is in the set (the oldest ones). */
export function rootsOf(commits: readonly CommitSummary[]): Oid[] {
  const inside = new Set(commits.map((c) => c.oid));
  return commits.filter((c) => c.parents.every((p) => !inside.has(p))).map((c) => c.oid);
}

/**
 * A warning when one of `oids` is published (on a remote-tracking branch). Published state is
 * closed under ancestry, so callers pass the oldest commits a command rewrites. A failing check
 * is not fatal (logged, no warning); cancellation is returned.
 */
export async function publishedWarning(
  session: QuerySession,
  published: PublishedStateService,
  oids: readonly Oid[],
  logger: { debug(msg: string, fields?: Readonly<Record<string, unknown>>): void },
  o?: CallOptions,
): AsyncResult<readonly Warning[]> {
  if (oids.length === 0) return ok([]);
  const r = await published.isPublished(session, oids, o);
  if (!r.ok) {
    if (isAbort(r.error)) return r;
    logger.debug('published check failed', { code: r.error.code });
    return ok([]);
  }
  const hits = oids.filter((oid) => r.value.get(oid) === true);
  return ok(
    hits.length === 0
      ? []
      : [
          warning(
            'rewrite.rewritesPublished',
            'The rebase rewrites commits that were already pushed; others may have them.',
            { commits: hits.join(',') },
          ),
        ],
  );
}

/** `InvalidArgument` for a range above {@link maxRangeCommits}. */
export function rangeTooLarge<T = never>(limit: number) {
  return rewriteFail<T>(
    'InvalidArgument',
    'rangeTooLarge',
    'The range has too many commits to rebase interactively.',
    { limit },
  );
}
