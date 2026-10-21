import type { RepoRelativePath } from '../model/index.js';

/**
 * What a generated patch is for. It decides which side of the diff is real (what the patch is
 * applied to) and therefore how unselected lines are treated:
 *
 * | mode      | diff the hunks come from   | apply the result with          | real side |
 * |-----------|----------------------------|--------------------------------|-----------|
 * | `stage`   | index -> worktree          | `git apply --cached`           | old       |
 * | `unstage` | HEAD -> index (`--cached`) | `git apply --cached --reverse` | new       |
 * | `discard` | index -> worktree          | `git apply --reverse`          | new       |
 * | `revert`  | parent -> commit           | `git apply --reverse` (worktree, or with `--index`/`--cached`) | new |
 *
 * On the old (real) side of a `stage` patch an unselected deletion stays as context and an
 * unselected addition is dropped; on the new (real) side of the other modes an unselected
 * addition stays as context and an unselected deletion is dropped.
 */
export type PatchMode = 'stage' | 'unstage' | 'discard' | 'revert';

/** The runtime list of {@link PatchMode} values. */
export const patchModes: readonly PatchMode[] = ['stage', 'unstage', 'discard', 'revert'];

/**
 * A selection of hunks, and optionally of lines inside them, of one file diff.
 *
 * `index` is the position of the hunk in `FileDiff.hunks`; `lines` are positions in
 * `Hunk.lines` (context positions are allowed and ignored). A hunk without `lines` is selected
 * whole; hunks not listed are not selected.
 */
export interface HunkSelection {
  readonly path: RepoRelativePath;
  readonly hunks: readonly { readonly index: number; readonly lines?: readonly number[] }[];
}
