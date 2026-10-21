/**
 * Side names of a conflict (F-091 "sides labelled by branch name"): what "current" (ours) and
 * "incoming" (theirs) are during the operation in progress. During a rebase "ours" is the
 * branch being rebased onto and "theirs" the commit being replayed, the classic inversion this
 * labelling removes.
 */
import type { HeadState, Oid, Ref, RepositoryOperationState } from '@git-averse/domain';
import { ok, type AsyncResult, type CallOptions } from '@git-averse/kernel';

import type { QuerySession } from '../../queries/index.js';

import { shortRef } from './support.js';

/** Display names of the two sides. */
export interface ConflictSides {
  /** Current: the branch (or commit) changes are applied to. */
  readonly ours: string;
  /** Incoming: the branch or commit being merged, replayed or picked (`''` when unknown). */
  readonly theirs: string;
}

/** Names commits after the refs pointing at them: local branch, remote branch, tag, else short id. */
export function refNamer(
  refs: readonly Pick<Ref, 'name' | 'oid' | 'peeled'>[],
): (oid: Oid) => string {
  const rank = (name: string): number =>
    name.startsWith('refs/heads/')
      ? 0
      : name.startsWith('refs/remotes/')
        ? 1
        : name.startsWith('refs/tags/')
          ? 2
          : 3;
  const best = new Map<string, string>();
  const sorted = [...refs].sort(
    (a, b) => rank(a.name) - rank(b.name) || (a.name < b.name ? -1 : 1),
  );
  for (const r of sorted) {
    if (rank(r.name) === 3 || r.name.endsWith('/HEAD')) continue;
    const target = r.peeled ?? r.oid;
    if (!best.has(target)) best.set(target, shortRef(r.name));
  }
  return (oid) => best.get(oid) ?? oid.slice(0, 7);
}

/** The side names for `state` with HEAD at `head` (pure). */
export function sideNames(
  state: RepositoryOperationState,
  head: HeadState,
  nameOf: (oid: Oid) => string,
): ConflictSides {
  const current =
    head.kind === 'branch' && head.ref !== undefined
      ? shortRef(head.ref)
      : head.oid === undefined
        ? 'HEAD'
        : nameOf(head.oid);
  switch (state.kind) {
    case 'merge': {
      const first = state.heads[0];
      return { ours: current, theirs: first === undefined ? '' : nameOf(first) };
    }
    case 'rebase':
      return {
        ours: state.onto === undefined ? current : nameOf(state.onto),
        theirs: state.headName === undefined ? '' : shortRef(state.headName),
      };
    case 'cherryPick':
      return { ours: current, theirs: nameOf(state.head) };
    case 'revert':
      return { ours: current, theirs: `revert of ${state.head.slice(0, 7)}` };
    case 'bisect':
    case 'none':
      return { ours: current, theirs: '' };
  }
}

/** Reads what {@link sideNames} needs. */
export async function readSides(
  session: QuerySession,
  state: RepositoryOperationState,
  o?: CallOptions,
): AsyncResult<ConflictSides> {
  const head = await session.engine.discovery.head(session.info, o);
  if (!head.ok) return head;
  const refs = await session.engine.refs.list(
    session.info,
    { patterns: ['refs/heads/', 'refs/remotes/', 'refs/tags/'] },
    o,
  );
  if (!refs.ok) return refs;
  return ok(sideNames(state, head.value, refNamer(refs.value)));
}
