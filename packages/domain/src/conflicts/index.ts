/**
 * Conflict model (module M-30, features F-091 to F-093): parser for git conflict markers in the
 * merge, diff3 and zdiff3 styles, a chunk model (ours/base/theirs/result), quick-resolve
 * operations, result assembly with validation, and side labels from marker and branch names.
 * Pure and synchronous: no I/O, no throwing for expected failures.
 *
 * Contract notes and deviations from the plan's interface sketch (kept minimal):
 *
 * 1. `parseConflicts(text, style?, opts?)`: the optional third argument sets the marker size
 *    (git's `conflict-marker-size` attribute; default 7). `style` is a dialect, not a guess:
 *    `merge` reads `|||||||` lines as content, `diff3`/`zdiff3` require a base section in every
 *    region, and omitting it accepts both per region. `zdiff3` cannot be told from `diff3` by
 *    the text, so a parsed file reports `zdiff3` only when the caller says so.
 * 2. `Resolve` operations take the file first and return `Result<ConflictFile>` (an index can be
 *    out of range): `takeOurs(f, chunk?)`, `takeTheirs(f, chunk?)`, `takeBoth(f, order, chunk?)`
 *    (`order` is `'ours-first' | 'theirs-first'`), `custom(f, chunk, text)`. `chunk` is one
 *    index, a list, or all chunks when omitted. Additive: `takeBase` (base toggle, F-092),
 *    `pick` (line checkboxes, F-092) and `reset` (undo a chunk's resolution).
 * 3. `renderConflicts(f)` renders resolved chunks as their result and unresolved ones with their
 *    original markers (the live output pane); for an untouched parse it is the identity.
 *    `assembleResult(f)` additionally requires every chunk resolved and no open/close marker
 *    in any resolution (`ErrorCode.Conflict`).
 * 4. `hasMarkers(text, markerSize?)` reports open or close marker lines of exactly the marker
 *    size, recognised as the parser does; lone `=======`/`|||||||` lines are ordinary content
 *    (reStructuredText, tables) and are not reported.
 * 5. Side labels: `sideLabels(f, hints?)` and `parseSideLabel(raw, paths?)` are additive; they
 *    implement "side labels from branch names" of the plan's purpose line.
 * 6. Side texts keep their line endings (CRLF stays CRLF); git always ends a side with a line
 *    ending inside a region, so `takeOurs` on every chunk equals the ours file whenever that
 *    file ends with a newline (git cannot record a missing final newline inside a region).
 * 7. Error details carry line numbers, chunk indices and counts only, never file content.
 */
export { assembleResult, renderConflicts } from './render.js';
export { hasMarkers } from './markers.js';
export {
  parseSideLabel,
  sideLabels,
  type SideLabel,
  type SideLabelHints,
  type SideLabelKind,
  type SideLabels,
} from './labels.js';
export { parseConflicts } from './parse.js';
export { Resolve, type ResolveApi } from './resolve.js';
export {
  conflictStyles,
  type BothOrder,
  type ChunkResolution,
  type ChunkSelector,
  type ConflictChunk,
  type ConflictFile,
  type ConflictLabels,
  type ConflictMarkers,
  type ConflictSegment,
  type ConflictSide,
  type ConflictStyle,
  type ContextSegment,
  type LinePick,
  type ParseConflictsOptions,
} from './types.js';
