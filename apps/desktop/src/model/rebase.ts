// Interactive-rebase planning and commit replay on the view model.
import { laneCommits, maxCol } from './graph';

import type { Commit } from './types';

export const REBASE_ACTIONS = ['pick', 'reword', 'squash', 'fixup', 'edit', 'drop'] as const;
export type RebaseAction = (typeof REBASE_ACTIONS)[number];

export interface TodoItem {
  readonly id: string;
  readonly action: RebaseAction;
  readonly msg: string;
}

export interface PlannedCommit extends TodoItem {
  /** How many todo items were folded into this commit (squash/fixup). */
  readonly n?: number;
}

/** Keyboard shortcuts in the interactive-rebase dialog. */
export const ACTION_KEYS: Readonly<Record<string, RebaseAction>> = {
  p: 'pick',
  r: 'reword',
  s: 'squash',
  f: 'fixup',
  e: 'edit',
  d: 'drop',
};

/** Resulting commits of a todo list: drops removed, squash/fixup folded into the previous commit. */
export function planRebase(todo: readonly TodoItem[]): PlannedCommit[] {
  const out: PlannedCommit[] = [];
  for (const r of todo) {
    if (r.action === 'drop') continue;
    const prev = out[out.length - 1];
    if ((r.action === 'squash' || r.action === 'fixup') && prev) {
      out[out.length - 1] = {
        ...prev,
        msg: r.action === 'squash' ? `${prev.msg} + ${r.msg}` : prev.msg,
        n: (prev.n ?? 1) + 1,
      };
      continue;
    }
    out.push({ ...r });
  }
  return out;
}

/** Moves an item within the todo list. */
export function moveItem<T>(list: readonly T[], from: number, to: number): T[] {
  if (from === to || from < 0 || to < 0 || from >= list.length || to >= list.length)
    return [...list];
  const next = [...list];
  const [m] = next.splice(from, 1);
  if (m !== undefined) next.splice(to, 0, m);
  return next;
}

/**
 * Replaces the commits of `lane` with `items`, chained onto `ontoId` and appended at the end of
 * the timeline (rebased commits are new commits).
 */
export function replayLane(
  commits: readonly Commit[],
  lane: number,
  ontoId: string,
  items: readonly Commit[],
): Commit[] {
  let col = maxCol(commits);
  let prev = ontoId;
  const ids = new Set(laneCommits(commits, lane).map((c) => c.id));
  const moved = items.map((c) => {
    const n: Commit = { ...c, parents: [prev], col: ++col, lane };
    prev = n.id;
    return n;
  });
  return [...commits.filter((c) => !ids.has(c.id)), ...moved];
}
