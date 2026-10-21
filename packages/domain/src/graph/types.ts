import type { Revspec } from '../model/index.js';

/**
 * One batch of commits in columnar form, as produced by a graph source (the git CLI parser or a
 * native accelerator) and consumed by {@link CommitGraphStore}.
 *
 * Layout, for `count` commits in display order (children before parents):
 * - `oids`: `count * oidLen` raw bytes, commit `k` at `k * oidLen`;
 * - `parentOffsets`: CSR offsets in units of parents; the parents of commit `k` are entries
 *   `parentOffsets[k] .. parentOffsets[k + 1]` of `parentOids` (raw bytes, entry `j` at
 *   `j * oidLen`). Normally `count + 1` long; a `count`-long array is accepted, the last
 *   commit's parents then run to the end of `parentOids`;
 * - `authorTimes`: author time in Unix seconds;
 * - `authorNames` / `authorEmails` / `subjects`: one string per commit (`%aN`, `%aE`, `%s`);
 * - `isMerge`: non-zero when the commit has two or more parents in git (kept even when a
 *   first-parent walk trims the parent list).
 *
 * The type lives in domain (not ports) because the parsers produce it and may only depend on
 * kernel and domain; ports re-export or mirror it structurally.
 */
export interface ColumnarBatch {
  readonly count: number;
  readonly oidLen: 20 | 32;
  readonly oids: Uint8Array;
  readonly parentOffsets: Uint32Array;
  readonly parentOids: Uint8Array;
  readonly authorTimes: Float64Array;
  readonly authorNames: readonly string[];
  readonly authorEmails: readonly string[];
  readonly subjects: readonly string[];
  readonly isMerge: Uint8Array;
}

/**
 * What the graph source should walk: the specification {@link resolveGraphQuery} derives from
 * the user's graph filters.
 *
 * This is the domain subset of the ports-level `GraphQuery` (which adds `paths`, `skip`,
 * `since` and `until`); every value of this type is assignable to it. An empty `include` means
 * "no commits" (never "HEAD", which is what a bare `git log` would do).
 */
export interface GraphQuery {
  /** Tips to walk from, as full OIDs (resolved under the snapshot read). */
  readonly include: readonly Revspec[];
  /** Commits whose ancestry is excluded (`^rev`). */
  readonly exclude: readonly Revspec[];
  readonly order: 'topo' | 'date';
  readonly limit?: number;
  readonly firstParent?: boolean;
  /** Author patterns (`--author`), matched case-insensitively by the source. */
  readonly authors?: readonly string[];
}
