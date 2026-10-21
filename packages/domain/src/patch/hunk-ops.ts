import { assertNever, invariant, ok, type Result } from '@git-averse/kernel';

import type { DiffLine, Hunk, HunkHeader } from '../model/index.js';

import { invalidPatchArgument } from './errors.js';
import type { PatchMode } from './types.js';

/**
 * Zero-based positions of a hunk: the number of lines of each side that precede it.
 *
 * Unified diff headers name the first line of a side (1-based), except for an empty side, whose
 * start is the line after which it sits (`@@ -5,0 +6,2 @@` inserts after old line 5; `-0,0` is
 * the start of the file). Working with positions makes both cases one formula.
 */
export interface HunkPositions {
  readonly oldPos: number;
  readonly newPos: number;
}

/** The positions a header describes. */
export function positionsOf(header: HunkHeader): HunkPositions {
  return {
    oldPos: Math.max(0, header.oldLines === 0 ? header.oldStart : header.oldStart - 1),
    newPos: Math.max(0, header.newLines === 0 ? header.newStart : header.newStart - 1),
  };
}

function startFor(pos: number, count: number): number {
  return count === 0 ? pos : pos + 1;
}

function withNumbers(
  line: DiffLine,
  oldNo: number | undefined,
  newNo: number | undefined,
): DiffLine {
  return {
    kind: line.kind,
    text: line.text,
    ...(oldNo === undefined ? {} : { oldNo }),
    ...(newNo === undefined ? {} : { newNo }),
    ...(line.noNewline === undefined ? {} : { noNewline: line.noNewline }),
  };
}

/**
 * A hunk with the given body placed at the given positions: counts, starts and the
 * `oldNo`/`newNo` of every line are derived from the body.
 */
export function makeHunk(
  lines: readonly DiffLine[],
  oldPos: number,
  newPos: number,
  section: string | undefined,
): Hunk {
  let o = oldPos;
  let n = newPos;
  const out: DiffLine[] = [];
  for (const line of lines) {
    switch (line.kind) {
      case 'context':
        o += 1;
        n += 1;
        out.push(withNumbers(line, o, n));
        break;
      case 'del':
        o += 1;
        out.push(withNumbers(line, o, undefined));
        break;
      case 'add':
        n += 1;
        out.push(withNumbers(line, undefined, n));
        break;
      default:
        assertNever(line.kind);
    }
  }
  const oldLines = o - oldPos;
  const newLines = n - newPos;
  const header: HunkHeader = {
    oldStart: startFor(oldPos, oldLines),
    oldLines,
    newStart: startFor(newPos, newLines),
    newLines,
    ...(section === undefined ? {} : { section }),
  };
  return { header, lines: out };
}

/**
 * `h` with `oldLines`/`newLines` and the line numbers recomputed from its body; the positions
 * of its header are kept (an empty side keeps the "line before" convention).
 */
export function recount(h: Hunk): Hunk {
  const { oldPos, newPos } = positionsOf(h.header);
  return makeHunk(h.lines, oldPos, newPos, h.header.section);
}

/**
 * Splits `h` before line `at` into two consecutive hunks: `lines[0, at)` and `lines[at, ...)`.
 * The second starts where the first ends on both sides, so together they describe exactly `h`.
 * `at` is clamped to `[0, lines.length]` (an end gives an empty hunk); it must be an integer.
 * The section text stays on the first hunk.
 */
export function splitHunk(h: Hunk, at: number): [Hunk, Hunk] {
  invariant(Number.isInteger(at), `splitHunk: index ${String(at)} is not an integer`);
  const k = Math.min(Math.max(at, 0), h.lines.length);
  const { oldPos, newPos } = positionsOf(h.header);
  const first = makeHunk(h.lines.slice(0, k), oldPos, newPos, h.header.section);
  const second = makeHunk(
    h.lines.slice(k),
    oldPos + first.header.oldLines,
    newPos + first.header.newLines,
    undefined,
  );
  return [first, second];
}

/** A line of a selected hunk with the position of the source line it came from. */
export interface TrackedLine {
  readonly line: DiffLine;
  readonly origin: number;
}

/** True for `stage`: the old side is real and the patch is applied forwards. */
export function isForward(mode: PatchMode): boolean {
  return mode === 'stage';
}

function dropNoNewline(line: DiffLine): DiffLine {
  return {
    kind: line.kind,
    text: line.text,
    ...(line.oldNo === undefined ? {} : { oldNo: line.oldNo }),
    ...(line.newNo === undefined ? {} : { newNo: line.newNo }),
  };
}

/**
 * The body of `h` restricted to the `selected` change lines, with source positions.
 *
 * Forward (`stage`, old side real): unselected deletions become context, unselected additions
 * are dropped. Reverse (new side real): unselected additions become context, unselected
 * deletions are dropped. The real side is never altered.
 *
 * `\ No newline at end of file` stays valid: only the last line of a side may lack its newline.
 * When a line without newline would be followed by more lines of the virtual side, a line that
 * exists only on the virtual side gets its newline back, and a context line is split into a
 * real-side line that keeps the missing newline plus a virtual-side copy that has one.
 */
export function selectTracked(
  h: Hunk,
  selected: ReadonlySet<number>,
  forward: boolean,
): TrackedLine[] {
  return fixNoNewline(classify(h, selected, forward), forward);
}

/** Step one of {@link selectTracked}: keeps, converts or drops each line. */
export function classify(h: Hunk, selected: ReadonlySet<number>, forward: boolean): TrackedLine[] {
  const kept: TrackedLine[] = [];
  h.lines.forEach((line, origin) => {
    if (line.kind === 'context' || selected.has(origin)) {
      kept.push({ line, origin });
      return;
    }
    const becomesContext = forward ? line.kind === 'del' : line.kind === 'add';
    if (becomesContext) kept.push({ line: { ...line, kind: 'context' }, origin });
  });
  return kept;
}

/**
 * Step two of {@link selectTracked}: repairs `\ No newline at end of file` markers that are no
 * longer on the last line of the virtual side. It runs on a whole run of touching hunks, since
 * a line is only "last" relative to everything that follows it.
 */
export function fixNoNewline(kept: readonly TrackedLine[], forward: boolean): TrackedLine[] {
  const virtualOnly: DiffLine['kind'] = forward ? 'add' : 'del';
  const realOnly: DiffLine['kind'] = forward ? 'del' : 'add';
  const out: TrackedLine[] = [];
  let virtualFollows = false;
  for (const entry of [...kept].reverse()) {
    const { line, origin } = entry;
    const onVirtual = line.kind !== realOnly;
    if (line.noNewline === true && virtualFollows && onVirtual) {
      if (line.kind === 'context') {
        const realLine: DiffLine = { ...line, kind: realOnly };
        const virtualLine: DiffLine = { ...dropNoNewline(line), kind: virtualOnly };
        // Built back to front: the deletion must come out first.
        if (forward) out.push({ line: virtualLine, origin }, { line: realLine, origin });
        else out.push({ line: realLine, origin }, { line: virtualLine, origin });
      } else {
        out.push({ line: dropNoNewline(line), origin });
      }
    } else {
      out.push(entry);
    }
    if (onVirtual) virtualFollows = true;
  }
  return out.reverse();
}

/** Checks that every position is an integer inside `[0, length)`. */
export function checkLineIndices(
  indices: readonly number[],
  length: number,
  hunkIndex: number,
): Result<ReadonlySet<number>> {
  for (const i of indices) {
    if (!Number.isInteger(i) || i < 0 || i >= length) {
      return invalidPatchArgument(
        'patch.lineOutOfRange',
        'The selection names a line that is not in the hunk.',
        { hunk: hunkIndex, line: i, lines: length },
      );
    }
  }
  return ok(new Set(indices));
}

/**
 * The hunk that results from selecting `lines` (positions in `h.lines`) of `h` for `mode`;
 * see {@link selectTracked}. Both positions of the header are kept, as if `h` were the only
 * hunk of its file; counts and line numbers are recomputed.
 *
 * @returns Err with InvalidArgument when a position is not a line of `h`.
 */
export function selectLines(h: Hunk, lines: readonly number[], mode: PatchMode): Result<Hunk> {
  const checked = checkLineIndices(lines, h.lines.length, 0);
  if (!checked.ok) return checked;
  const tracked = selectTracked(h, checked.value, isForward(mode));
  const { oldPos, newPos } = positionsOf(h.header);
  return ok(
    makeHunk(
      tracked.map((t) => t.line),
      oldPos,
      newPos,
      h.header.section,
    ),
  );
}
