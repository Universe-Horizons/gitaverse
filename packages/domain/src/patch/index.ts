/**
 * Patch algebra (module M-08): hunk and line selections of a `FileDiff` turned into unified
 * patches for `git apply`, patch reversal, hunk splitting and header recomputation.
 *
 * Contract notes and deviations from the plan's interface sketch (kept minimal):
 *
 * 1. `selectLines(h, lines, mode)`: the sketch leaves `mode` untyped; it is the exported
 *    `PatchMode` union (`'stage' | 'unstage' | 'discard' | 'revert'`), the same as `build`'s.
 *    `PatchAlgebraApi` is exported as the type of the `PatchAlgebra` object.
 * 2. Direction: `build` returns patches in the diff's own direction. `stage` patches are for
 *    `git apply --cached`; `unstage` for `git apply --cached --reverse`; `discard` and `revert`
 *    for `git apply --reverse` (worktree; `revert` may add `--index`/`--cached`/`--3way`). The
 *    real side (old for `stage`, new otherwise) is never altered; unselected lines are context
 *    or dropped accordingly. `reverse(build(...))` gives the same change for plain `git apply`.
 * 3. `DiffLine.text` holds the line without its LF but WITH the CR of a CRLF line; patches are
 *    written byte for byte and split on LF only. (A parser that strips CR loses mixed EOLs.)
 * 4. File-level changes (mode change, creation, deletion, rename, copy) belong to a whole-file
 *    selection. A partial selection patches the content of the file on the real side, except
 *    when that file does not exist there (creation/rename/copy staged, deletion reverted): then
 *    the creation/deletion/rename/copy header is kept, without a mode change. Reverting or
 *    unstaging a whole copy is `Unsupported` (the reverse of a copy is a deletion the patch
 *    cannot express); so is `reverse()` of a copy or binary patch.
 * 5. Hunks that touch on the real side (e.g. both halves of `splitHunk`) are merged by `build`,
 *    so a selection inside a split hunk keeps the neighbouring context `git apply` needs.
 *    `splitHunk(h, at)` clamps `at` to `[0, h.lines.length]` and asserts it is an integer.
 * 6. Patches keep all context of the source hunks; zero-context diffs (`-U0`) need
 *    `git apply --unidiff-zero`, which is the caller's choice.
 */
export { PatchAlgebra, type PatchAlgebraApi } from './patch-algebra.js';
export type { HunkSelection, PatchMode } from './types.js';
