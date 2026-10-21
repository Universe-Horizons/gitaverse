import type { Result } from '@git-averse/kernel';
import { assertNever, ok } from '@git-averse/kernel';

import { detectEol } from '../text/index.js';

import { conflictArgumentError, conflictParseError } from './errors.js';
import { DEFAULT_MARKER_SIZE, MAX_MARKER_SIZE, lineSpans, matchMarker } from './markers.js';
import type {
  ConflictChunk,
  ConflictFile,
  ConflictLabels,
  ConflictMarkers,
  ConflictSegment,
  ConflictStyle,
  ParseConflictsOptions,
} from './types.js';

/** Offsets and labels of the region being read; `state` is the section being read. */
interface OpenRegion {
  state: 'ours' | 'base' | 'theirs';
  startLine: number;
  openStart: number;
  oursStart: number;
  oursEnd: number;
  baseMarkerStart: number;
  baseStart: number;
  baseEnd: number;
  sepStart: number;
  theirsStart: number;
  openLabel: string | undefined;
  baseLabel: string | undefined;
}

function markerError(
  kind: string,
  line: number,
  startLine: number,
): ReturnType<typeof conflictParseError> {
  return conflictParseError(
    'conflicts.parse.unexpectedMarker',
    'Unexpected conflict marker {marker} on line {line} in the region opened on line {start}.',
    { marker: kind, line: line + 1, start: startLine + 1 },
  );
}

function labels(
  ours: string | undefined,
  base: string | undefined,
  theirs: string | undefined,
): ConflictLabels {
  return {
    ...(ours === undefined ? {} : { ours }),
    ...(base === undefined ? {} : { base }),
    ...(theirs === undefined ? {} : { theirs }),
  };
}

/**
 * Parses text that may contain git conflict regions into a {@link ConflictFile}.
 *
 * Grammar (per region, markers of exactly `markerSize` characters):
 * `<<<<<<< [ours]` ours-lines [`||||||| [base]` base-lines] `=======` theirs-lines
 * `>>>>>>> [theirs]`. Outside a region only an open marker is significant; stray `|`, `=` and
 * `>` runs are content, as in git's rerere. Inside a region a marker that cannot start the next
 * section is content when only one marker kind may follow (a `|||||||` line in the base, a
 * `|||||||` or `=======` line in theirs: reStructuredText underlines, tables), and an error
 * otherwise (a nested open marker, a close marker before the separator). A side line that is
 * exactly the next expected marker (an ours or base line `=======`) cannot be told apart from
 * it; git's own rerere has the same limit.
 *
 * `style` selects the dialect: `merge` treats `|||||||` lines as content; `diff3` and `zdiff3`
 * require a base section in every region; omitted, a base section is optional per region and
 * the file's style is `diff3` when any region has one, else `merge`.
 *
 * Never throws; linear in the size of the text. The parse is lossless:
 * `renderConflicts(parseConflicts(t).value) === t`.
 *
 * @returns Err with `ParseError` for an unterminated region, a nested open marker, a close
 *   marker before the separator, or (diff3/zdiff3) a region without a base section; `InvalidArgument` for a
 *   `markerSize` that is not an integer in 1..64. Error details carry line numbers only.
 */
export function parseConflicts(
  text: string,
  style?: ConflictStyle,
  opts: ParseConflictsOptions = {},
): Result<ConflictFile> {
  const size = opts.markerSize ?? DEFAULT_MARKER_SIZE;
  if (!Number.isInteger(size) || size < 1 || size > MAX_MARKER_SIZE) {
    return conflictArgumentError(
      'conflicts.parse.markerSize',
      'The conflict marker size must be an integer from 1 to {max}.',
      { max: MAX_MARKER_SIZE },
    );
  }
  const allowBase = style !== 'merge';
  const requireBase = style === 'diff3' || style === 'zdiff3' ? style : undefined;

  const segments: ConflictSegment[] = [];
  const chunks: ConflictChunk[] = [];
  let contextStart = 0;
  let contextLine = 0;
  let region: OpenRegion | undefined;
  let line = -1;
  let anyBase = false;

  const flushContext = (end: number): void => {
    if (end > contextStart) {
      segments.push({
        kind: 'context',
        startLine: contextLine,
        text: text.slice(contextStart, end),
      });
    }
  };

  for (const span of lineSpans(text)) {
    line++;
    const m = matchMarker(text, span.start, span.contentEnd, size);
    if (m === undefined) continue;
    if (region === undefined) {
      if (m.kind !== 'open') continue;
      flushContext(span.start);
      region = {
        state: 'ours',
        startLine: line,
        openStart: span.start,
        oursStart: span.end,
        oursEnd: span.end,
        baseMarkerStart: -1,
        baseStart: -1,
        baseEnd: -1,
        sepStart: -1,
        theirsStart: -1,
        openLabel: m.label,
        baseLabel: undefined,
      };
      continue;
    }
    const r = region;
    if (m.kind === 'base' && !allowBase) continue;
    switch (r.state) {
      case 'ours':
        if (m.kind === 'base') {
          r.oursEnd = span.start;
          r.baseMarkerStart = span.start;
          r.baseStart = span.end;
          r.baseLabel = m.label;
          r.state = 'base';
          continue;
        }
        if (m.kind !== 'separator') return markerError(m.kind, line, r.startLine);
        if (requireBase !== undefined) {
          return conflictParseError(
            'conflicts.parse.missingBase',
            'The conflict region opened on line {start} has no base section ({style} style).',
            { start: r.startLine + 1, style: requireBase },
          );
        }
        r.oursEnd = span.start;
        r.sepStart = span.start;
        r.theirsStart = span.end;
        r.state = 'theirs';
        continue;
      case 'base':
        if (m.kind === 'base') continue; // only the separator can follow: content
        if (m.kind !== 'separator') return markerError(m.kind, line, r.startLine);
        r.baseEnd = span.start;
        r.sepStart = span.start;
        r.theirsStart = span.end;
        r.state = 'theirs';
        continue;
      case 'theirs': {
        if (m.kind === 'open') return markerError(m.kind, line, r.startLine);
        if (m.kind !== 'close') continue; // only the close marker can follow: content
        const hasBase = r.baseMarkerStart !== -1;
        anyBase ||= hasBase;
        const markers: ConflictMarkers = {
          open: text.slice(r.openStart, r.oursStart),
          ...(hasBase ? { base: text.slice(r.baseMarkerStart, r.baseStart) } : {}),
          separator: text.slice(r.sepStart, r.theirsStart),
          close: text.slice(span.start, span.end),
        };
        const chunk: ConflictChunk = {
          kind: 'conflict',
          index: chunks.length,
          startLine: r.startLine,
          endLine: line + 1,
          ours: text.slice(r.oursStart, r.oursEnd),
          ...(hasBase ? { base: text.slice(r.baseStart, r.baseEnd) } : {}),
          theirs: text.slice(r.theirsStart, span.start),
          labels: labels(r.openLabel, hasBase ? r.baseLabel : undefined, m.label),
          markers,
        };
        chunks.push(chunk);
        segments.push(chunk);
        region = undefined;
        contextStart = span.end;
        contextLine = line + 1;
        continue;
      }
      default:
        return assertNever(r.state);
    }
  }
  if (region !== undefined) {
    return conflictParseError(
      'conflicts.parse.unterminated',
      'The conflict region opened on line {start} has no closing marker.',
      { start: region.startLine + 1 },
    );
  }
  flushContext(text.length);
  return ok({
    style: style ?? (anyBase ? 'diff3' : 'merge'),
    markerSize: size,
    eol: detectEol(text),
    segments,
    chunks,
  });
}
