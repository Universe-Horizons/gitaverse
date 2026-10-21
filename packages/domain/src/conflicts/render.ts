import type { Result } from '@git-averse/kernel';
import { assertNever, ok } from '@git-averse/kernel';

import { conflictUnresolvedError } from './errors.js';
import { hasMarkers } from './markers.js';
import type { ConflictChunk, ConflictFile } from './types.js';

/** The original marked-up text of a chunk (markers and sides, verbatim). */
function renderChunkMarkers(c: ConflictChunk): string {
  // `markers.base` and `base` are present together (diff3 regions) or both absent.
  const base = (c.markers.base ?? '') + (c.base ?? '');
  return c.markers.open + c.ours + base + c.markers.separator + c.theirs + c.markers.close;
}

/**
 * Renders the file: context verbatim, resolved chunks as their `result`, unresolved chunks with
 * their original markers. This is the live "output" view of a partly resolved file; for a file
 * fresh from `parseConflicts` it returns the parsed text unchanged (render∘parse = identity).
 */
export function renderConflicts(f: ConflictFile): string {
  const parts: string[] = [];
  for (const s of f.segments) {
    switch (s.kind) {
      case 'context':
        parts.push(s.text);
        break;
      case 'conflict':
        parts.push(s.result ?? renderChunkMarkers(s));
        break;
      default:
        return assertNever(s);
    }
  }
  return parts.join('');
}

/**
 * Builds the merge result of a fully resolved file and validates it.
 *
 * Context is copied verbatim (it cannot hold an open marker: the parser would have started a
 * region); every resolved chunk contributes its `result`, which must not contain an open or
 * close marker of the file's marker size (see `hasMarkers`). Sides of a parsed region never
 * hold one, so only free text (`Resolve.custom`) can fail this check, e.g. markers left in the
 * editable output pane. Nested virtual-base markers (size + 2) in a base side are content.
 *
 * @returns Err with `Conflict` when a chunk is unresolved (details: `unresolved` count and the
 *   1-based `line` of the first one) or when a resolution still contains markers (details:
 *   `chunk` index and `line`).
 */
export function assembleResult(f: ConflictFile): Result<string> {
  let unresolved = 0;
  let first: ConflictChunk | undefined;
  let marked: ConflictChunk | undefined;
  for (const c of f.chunks) {
    if (c.result === undefined) {
      unresolved++;
      first ??= c;
    } else if (marked === undefined && hasMarkers(c.result, f.markerSize)) {
      marked = c;
    }
  }
  if (first !== undefined) {
    return conflictUnresolvedError(
      'conflicts.assemble.unresolved',
      '{unresolved} conflict(s) are not resolved; the first starts on line {line}.',
      { unresolved, line: first.startLine + 1 },
    );
  }
  if (marked !== undefined) {
    return conflictUnresolvedError(
      'conflicts.assemble.markersLeft',
      'The resolution of the conflict on line {line} still contains conflict markers.',
      { chunk: marked.index, line: marked.startLine + 1 },
    );
  }
  return ok(renderConflicts(f));
}
