import { ok, type Result } from '@git-averse/kernel';

import type { FileDiff, Hunk } from '../model/index.js';

import { invalidPatchArgument, unsupportedPatch } from './errors.js';
import {
  checkLineIndices,
  classify,
  fixNoNewline,
  isForward,
  makeHunk,
  positionsOf,
  type TrackedLine,
} from './hunk-ops.js';
import { PatchWriter, fileChangeOf, type FileChange } from './render.js';
import type { HunkSelection, PatchMode } from './types.js';

/** A run of selected lines placed on the real side of the target. */
interface Group {
  readonly lines: TrackedLine[];
  readonly realPos: number;
  realCount: number;
  virtualCount: number;
  hasChanges: boolean;
  readonly section: string | undefined;
}

type Picked = ReadonlyMap<number, ReadonlySet<number>>;

function changeIndices(h: Hunk): number[] {
  const out: number[] = [];
  h.lines.forEach((l, i) => {
    if (l.kind !== 'context') out.push(i);
  });
  return out;
}

function checkFile(file: FileDiff, sel: HunkSelection): Result<void> {
  const params = { path: file.path };
  if (sel.path !== file.path) {
    return invalidPatchArgument(
      'patch.pathMismatch',
      'The selection belongs to a different file.',
      { path: file.path, selected: sel.path },
    );
  }
  if (file.binary) {
    return unsupportedPatch('patch.binary', 'Binary files cannot be patched by lines.', params);
  }
  if (file.truncated) {
    return unsupportedPatch(
      'patch.truncated',
      'The diff of this file was truncated; load it in full first.',
      params,
    );
  }
  if (file.status === 'T' || file.status === 'U' || file.status === 'X') {
    return unsupportedPatch(
      'patch.status',
      'Type changes and unmerged files cannot be patched by lines.',
      { ...params, status: file.status },
    );
  }
  for (const h of file.hunks) {
    for (const l of h.lines) {
      if (l.text.includes('\n')) {
        return invalidPatchArgument(
          'patch.lineBreakInLine',
          'A diff line contains a line break.',
          params,
        );
      }
    }
  }
  return ok(undefined);
}

function pick(file: FileDiff, sel: HunkSelection): Result<Picked> {
  const picked = new Map<number, ReadonlySet<number>>();
  for (const entry of sel.hunks) {
    const h = file.hunks[entry.index];
    if (!Number.isInteger(entry.index) || h === undefined) {
      return invalidPatchArgument(
        'patch.hunkOutOfRange',
        'The selection names a hunk that is not in the diff.',
        { hunk: entry.index, hunks: file.hunks.length },
      );
    }
    if (picked.has(entry.index)) {
      return invalidPatchArgument('patch.duplicateHunk', 'A hunk is selected twice.', {
        hunk: entry.index,
      });
    }
    if (entry.lines === undefined) {
      picked.set(entry.index, new Set(changeIndices(h)));
      continue;
    }
    const checked = checkLineIndices(entry.lines, h.lines.length, entry.index);
    if (!checked.ok) return checked;
    picked.set(entry.index, checked.value);
  }
  return ok(picked);
}

function isWhole(file: FileDiff, picked: Picked): boolean {
  return file.hunks.every((h, i) => {
    const set = picked.get(i);
    return set !== undefined && changeIndices(h).every((j) => set.has(j));
  });
}

/**
 * Whether a whole-file selection without hunks still carries a change `git apply` accepts
 * (`git apply` rejects a bare `diff --git` header: "No valid patches in input").
 */
function hasFileLevelChange(file: FileDiff): boolean {
  if (file.status === 'A' || file.status === 'D') return true;
  if ((file.status === 'R' || file.status === 'C') && file.origPath !== undefined) return true;
  return file.modeOld !== undefined && file.modeNew !== undefined && file.modeOld !== file.modeNew;
}

/**
 * Groups the selected hunks on the real side. Hunks that touch there (for example the two
 * halves of `splitHunk`) are joined, so context next to a selected change is never lost; an
 * unselected hunk still contributes its context to a neighbour it touches.
 */
function groupHunks(file: FileDiff, picked: Picked, forward: boolean): Result<Group[]> {
  const groups: Group[] = [];
  let realEnd = 0;
  for (const [i, h] of file.hunks.entries()) {
    const tracked = classify(h, picked.get(i) ?? new Set<number>(), forward);
    const pos = positionsOf(h.header);
    const realPos = forward ? pos.oldPos : pos.newPos;
    if (realPos < realEnd) {
      return invalidPatchArgument(
        'patch.overlappingHunks',
        'The hunks of the diff overlap or are out of order.',
        { hunk: i },
      );
    }
    const last = groups[groups.length - 1];
    const group: Group =
      last !== undefined && realPos === realEnd
        ? last
        : {
            lines: [],
            realPos,
            realCount: 0,
            virtualCount: 0,
            hasChanges: false,
            section: h.header.section,
          };
    if (group !== last) groups.push(group);
    // One push per line: spreading a hunk of 10^5+ lines into `push` overflows the call stack.
    for (const entry of tracked) {
      group.lines.push(entry);
      const { line } = entry;
      if (line.kind === 'context') {
        group.realCount += 1;
        group.virtualCount += 1;
        continue;
      }
      group.hasChanges = true;
      const isReal = forward ? line.kind === 'del' : line.kind === 'add';
      if (isReal) group.realCount += 1;
      else group.virtualCount += 1;
    }
    realEnd = group.realPos + group.realCount;
  }
  return ok(groups.filter((g) => g.hasChanges));
}

function place(groups: readonly Group[], forward: boolean): Hunk[] {
  let delta = 0;
  return groups.map((g) => {
    const virtualPos = g.realPos + delta;
    delta += g.virtualCount - g.realCount;
    const lines = fixNoNewline(g.lines, forward).map((t) => t.line);
    return forward
      ? makeHunk(lines, g.realPos, virtualPos, g.section)
      : makeHunk(lines, virtualPos, g.realPos, g.section);
  });
}

/**
 * The file-level part of the patch. A whole-file selection carries the full change (mode change,
 * creation, deletion, rename, copy). A partial one is a plain content change of the file on the
 * real side, unless that file does not exist there (a creation, rename or copy applied forwards;
 * a deletion applied in reverse), in which case the creation/deletion/rename/copy is kept and
 * only the mode change is left out.
 */
function changeFor(file: FileDiff, whole: boolean, forward: boolean): Result<FileChange> {
  if (!forward && file.status === 'C' && whole && file.origPath !== undefined) {
    return unsupportedPatch(
      'patch.reverseCopy',
      'A whole copied file cannot be reverted by a patch; remove the copy instead.',
      { path: file.path },
    );
  }
  if (whole) return ok(fileChangeOf(file, { modes: true }));
  const realExists = forward
    ? file.status !== 'A' &&
      !((file.status === 'R' || file.status === 'C') && file.origPath !== undefined)
    : file.status !== 'D';
  if (!realExists) return ok(fileChangeOf(file, { modes: false }));
  const realPath = forward ? (file.origPath ?? file.path) : file.path;
  return ok({ kind: 'modify', path: realPath });
}

/**
 * Builds the patch that applies the selected hunks/lines of `file` for `mode` (see
 * {@link PatchMode} for the `git apply` flags each mode is meant for).
 *
 * The patch keeps every context line of the source hunks, recomputes all hunk headers, writes
 * line text byte for byte (CRLF survives) and keeps `\ No newline at end of file` valid. A file
 * without hunks (pure mode change, rename or empty new file) is selected with `hunks: []`.
 *
 * @returns Err with InvalidArgument when the selection names another file, a missing or
 *   duplicate hunk or a line outside its hunk, selects no change, or the hunks overlap;
 *   Err with Unsupported for binary, truncated, type-changed or unmerged files, line-level
 *   selections in submodule diffs, and reverting a whole copy.
 */
export function build(file: FileDiff, sel: HunkSelection, mode: PatchMode): Result<string> {
  const valid = checkFile(file, sel);
  if (!valid.ok) return valid;
  const picked = pick(file, sel);
  if (!picked.ok) return picked;
  const forward = isForward(mode);
  const whole = isWhole(file, picked.value);
  if (file.submodule === true && !whole) {
    return unsupportedPatch(
      'patch.submodulePartial',
      'A submodule change can only be selected as a whole.',
      { path: file.path },
    );
  }
  const groups = groupHunks(file, picked.value, forward);
  if (!groups.ok) return groups;
  const hunks = place(groups.value, forward);
  if (hunks.length === 0 && !(whole && hasFileLevelChange(file))) {
    return invalidPatchArgument('patch.emptySelection', 'The selection contains no change.', {
      path: file.path,
    });
  }
  const change = changeFor(file, whole, forward);
  if (!change.ok) return change;
  return ok(new PatchWriter().file(change.value, hunks).build());
}
