/**
 * Marker-line recognition, following git's own rules (`rerere.c` `is_cmarker`, xdiff output):
 * a marker is exactly `size` copies of its character at the start of a line, followed by the end
 * of the line or by whitespace and a label. `<` and `>` take a space before the label; `|` and
 * `=` also accept a tab. A longer or shorter run (a nested virtual-base conflict uses size + 2)
 * or a run followed by any other character is ordinary content.
 */

/** Default marker length (git's `DEFAULT_CONFLICT_MARKER_SIZE`). */
export const DEFAULT_MARKER_SIZE = 7;
/** Largest accepted marker length; git has no limit, this only bounds hostile input. */
export const MAX_MARKER_SIZE = 64;

export type MarkerKind = 'open' | 'base' | 'separator' | 'close';

export interface MarkerMatch {
  readonly kind: MarkerKind;
  /** Text after the marker and its whitespace; undefined for a bare marker. */
  readonly label?: string;
}

const kindByChar: Readonly<Record<string, MarkerKind>> = {
  '<': 'open',
  '|': 'base',
  '=': 'separator',
  '>': 'close',
};

/** A line of `text`: `[start, contentEnd)` without its line ending, `[start, end)` with it. */
export interface LineSpan {
  readonly start: number;
  readonly contentEnd: number;
  readonly end: number;
}

/**
 * Yields the lines of `text` (split on LF; a CR directly before the LF belongs to the line
 * ending). A final line without LF is yielded when non-empty.
 */
export function* lineSpans(text: string): Generator<LineSpan> {
  let start = 0;
  while (start < text.length) {
    const lf = text.indexOf('\n', start);
    if (lf === -1) {
      yield { start, contentEnd: text.length, end: text.length };
      return;
    }
    const contentEnd = lf > start && text.charCodeAt(lf - 1) === 13 ? lf - 1 : lf;
    yield { start, contentEnd, end: lf + 1 };
    start = lf + 1;
  }
}

/** Classifies the line `text[start, contentEnd)` as a marker of exactly `size` characters. */
export function matchMarker(
  text: string,
  start: number,
  contentEnd: number,
  size: number,
): MarkerMatch | undefined {
  if (contentEnd - start < size) return undefined;
  const ch = text.charAt(start);
  const kind = kindByChar[ch];
  if (kind === undefined) return undefined;
  for (let i = start + 1; i < start + size; i++) {
    if (text.charAt(i) !== ch) return undefined;
  }
  const after = start + size;
  if (after === contentEnd) return { kind };
  const sep = text.charAt(after);
  const labelled = sep === ' ' || (sep === '\t' && (kind === 'base' || kind === 'separator'));
  if (!labelled) return undefined;
  return { kind, label: text.slice(after + 1, contentEnd) };
}

/**
 * True when `text` still contains an open (`<<<<<<<`) or close (`>>>>>>>`) conflict marker line
 * of exactly `markerSize` characters (default 7), recognised as the parser does. Lone `=======`
 * and `|||||||` lines are not reported: they are common in ordinary content (reStructuredText
 * underlines, ASCII tables) and git never leaves them without an open marker. Runs of other
 * lengths are content (nested virtual-base markers use the size + 2; check them with that size).
 */
export function hasMarkers(text: string, markerSize: number = DEFAULT_MARKER_SIZE): boolean {
  const size =
    Number.isInteger(markerSize) && markerSize >= 1 && markerSize <= MAX_MARKER_SIZE
      ? markerSize
      : DEFAULT_MARKER_SIZE;
  for (const span of lineSpans(text)) {
    const m = matchMarker(text, span.start, span.contentEnd, size);
    if (m !== undefined && (m.kind === 'open' || m.kind === 'close')) return true;
  }
  return false;
}
