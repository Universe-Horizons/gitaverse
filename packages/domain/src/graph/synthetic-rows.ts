import type {
  Oid,
  RefName,
  RepoPath,
  RepositoryOperationState,
  StashRef,
  WorkingTreeStatus,
  Worktree,
} from '../model/index.js';

/** Change counts of a WIP row. */
export interface WipCounts {
  readonly staged: number;
  readonly unstaged: number;
  readonly untracked: number;
  readonly conflicted: number;
}

/**
 * A working-directory row (F-002): one per worktree with uncommitted work, drawn on top of the
 * graph above the worktree's HEAD commit.
 */
export interface WipRow {
  readonly kind: 'wip';
  /** Stable id: `wip:<worktree path>`. */
  readonly id: string;
  readonly worktreePath: RepoPath;
  readonly isMain: boolean;
  /** The commit the row hangs off (the worktree's HEAD); absent on an unborn branch. */
  readonly parent?: Oid;
  readonly branch?: RefName;
  /** Absent while the worktree's status is not known yet. */
  readonly counts?: WipCounts;
  /** Merge, rebase, ... in progress in this worktree. */
  readonly operation?: RepositoryOperationState['kind'];
}

/** A stash row (F-011), drawn as a node off its base commit. */
export interface StashRow {
  readonly kind: 'stash';
  /** Stable id: `stash:<stash commit oid>` (the index shifts when stashes are pushed). */
  readonly id: string;
  readonly index: number;
  readonly oid: Oid;
  /** The commit the stash was taken on. */
  readonly parent: Oid;
  readonly message: string;
  /** Unix seconds. */
  readonly time: number;
}

/** A row that is not a commit of the walk. */
export type SyntheticRow = WipRow | StashRow;

function countsOf(status: WorkingTreeStatus): WipCounts {
  let staged = 0;
  let unstaged = 0;
  let untracked = 0;
  let conflicted = 0;
  for (const e of status.entries) {
    if (e.conflict !== undefined || e.index === 'U' || e.worktree === 'U') {
      conflicted += 1;
    } else if (e.index === '?') {
      untracked += 1;
    } else if (e.index !== '!') {
      if (e.index !== '.') staged += 1;
      if (e.worktree !== '.') unstaged += 1;
    }
  }
  return { staged, unstaged, untracked, conflicted };
}

function hasWork(c: WipCounts): boolean {
  return c.staged + c.unstaged + c.untracked + c.conflicted > 0;
}

function comparePaths(a: string, b: string): number {
  return a < b ? -1 : a > b ? 1 : 0;
}

/** Builders of the synthetic rows. */
// The plan fixes this API as a class with static builders (`SyntheticRows.wip(...)`).
// eslint-disable-next-line @typescript-eslint/no-extraneous-class
export class SyntheticRows {
  /**
   * WIP rows: one per non-bare worktree that has changes or an operation in progress, plus one
   * per worktree whose status is still unknown (`counts` absent), so the row does not pop in
   * late. The main worktree comes first, then the others by path. Ignored files never count.
   */
  static wip(
    worktrees: readonly { worktree: Worktree; status?: WorkingTreeStatus }[],
  ): readonly SyntheticRow[] {
    const rows: WipRow[] = [];
    for (const { worktree, status } of worktrees) {
      if (worktree.isBare) continue;
      const base = {
        kind: 'wip' as const,
        id: `wip:${worktree.path}`,
        worktreePath: worktree.path,
        isMain: worktree.isMain,
        ...(worktree.head === undefined ? {} : { parent: worktree.head }),
        ...(worktree.branch === undefined ? {} : { branch: worktree.branch }),
      };
      if (status === undefined) {
        rows.push(base);
        continue;
      }
      const counts = countsOf(status);
      const operation = status.operation.kind;
      if (!hasWork(counts) && operation === 'none') continue;
      const parent = status.head.oid ?? worktree.head;
      rows.push({
        ...base,
        ...(parent === undefined ? {} : { parent }),
        counts,
        ...(operation === 'none' ? {} : { operation }),
      });
    }
    rows.sort(
      (a, b) => Number(b.isMain) - Number(a.isMain) || comparePaths(a.worktreePath, b.worktreePath),
    );
    return rows;
  }

  /** Stash rows, newest (`stash@{0}`) first, each hanging off its base commit. */
  static stashes(stashes: readonly StashRef[]): readonly SyntheticRow[] {
    return stashes
      .slice()
      .sort((a, b) => a.index - b.index)
      .map((s): StashRow => ({
        kind: 'stash',
        id: `stash:${s.oid}`,
        index: s.index,
        oid: s.oid,
        parent: s.baseOid,
        message: s.message,
        time: s.time,
      }));
  }
}
