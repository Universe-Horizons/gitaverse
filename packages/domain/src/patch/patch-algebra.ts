import type { Result } from '@git-averse/kernel';

import type { FileDiff, Hunk } from '../model/index.js';

import { build } from './build.js';
import { recount, selectLines, splitHunk } from './hunk-ops.js';
import { renderFileDiff } from './render.js';
import { reverse } from './reverse.js';
import type { HunkSelection, PatchMode } from './types.js';

/** The operations of the patch algebra (see each function for its contract). */
export interface PatchAlgebraApi {
  /**
   * The patch applying the selected hunks/lines of `file` for `mode`.
   *
   * @returns Err with InvalidArgument for a selection that does not fit the diff or selects no
   *   change; Err with Unsupported for binary, truncated, type-changed or unmerged files.
   */
  build(file: FileDiff, sel: HunkSelection, mode: PatchMode): Result<string>;
  /**
   * The patch that undoes `patch`.
   *
   * @returns Err with ParseError for malformed hunks; Err with Unsupported for binary patches
   *   and copies.
   */
  reverse(patch: string): Result<string>;
  /** A file diff as git patch text. */
  renderFileDiff(f: FileDiff): string;
  /** Two consecutive hunks: `h.lines` before and from `at`. */
  splitHunk(h: Hunk, at: number): [Hunk, Hunk];
  /**
   * The hunk keeping only the selected change lines of `h` for `mode`.
   *
   * @returns Err with InvalidArgument when a position is not a line of `h`.
   */
  selectLines(h: Hunk, lines: readonly number[], mode: PatchMode): Result<Hunk>;
  /** `h` with counts and line numbers recomputed from its body. */
  recount(h: Hunk): Hunk;
}

/**
 * Pure hunk/line selection algebra: turns selections of a `FileDiff` into unified patches that
 * `git apply` accepts (stage, unstage, discard, revert), reverses patches, splits hunks and
 * recomputes their headers. Every function is total and synchronous; nothing performs I/O.
 */
export const PatchAlgebra: PatchAlgebraApi = Object.freeze({
  build,
  reverse,
  renderFileDiff,
  splitHunk,
  selectLines,
  recount,
});
