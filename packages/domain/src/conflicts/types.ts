import type { EolStyle } from '../text/index.js';

/** Conflict-marker styles git writes (`merge.conflictStyle`). */
export const conflictStyles = ['merge', 'diff3', 'zdiff3'] as const;

/**
 * `merge`: ours and theirs only. `diff3`: ours, base and theirs. `zdiff3`: the diff3 syntax with
 * the lines common to both sides moved out of the region (textually identical to `diff3`).
 */
export type ConflictStyle = (typeof conflictStyles)[number];

/** A side of a conflict region. `ours` is "current", `theirs` is "incoming". */
export type ConflictSide = 'ours' | 'base' | 'theirs';

/** Order of the two sides for {@link ChunkResolution} `both`. */
export type BothOrder = 'ours-first' | 'theirs-first';

/**
 * The four marker lines of a region exactly as they appear in the file, each with its own line
 * ending (the close marker of the last line of a file may have none). Kept verbatim so that
 * rendering an unresolved file reproduces it byte for byte.
 */
export interface ConflictMarkers {
  readonly open: string;
  /** Present only for diff3/zdiff3 regions. */
  readonly base?: string;
  readonly separator: string;
  readonly close: string;
}

/**
 * Marker labels: the text after the marker and one space, without the line ending (`HEAD`,
 * `feature`, `181d28f (subject):path`, `merged common ancestors`). Absent for a bare marker.
 */
export interface ConflictLabels {
  readonly ours?: string;
  readonly base?: string;
  readonly theirs?: string;
}

/** How a chunk was resolved; the produced text is {@link ConflictChunk.result}. */
export type ChunkResolution =
  | { readonly kind: 'ours' }
  | { readonly kind: 'theirs' }
  | { readonly kind: 'base' }
  | { readonly kind: 'both'; readonly order: BothOrder }
  | { readonly kind: 'pick' }
  | { readonly kind: 'custom' };

/**
 * One conflict region. Side texts are whole lines including their line endings (`''` when the
 * side is empty, e.g. a deletion); they are exact slices of the parsed text.
 */
export interface ConflictChunk {
  readonly kind: 'conflict';
  /** Position among the file's chunks (0-based). */
  readonly index: number;
  /** 0-based line of the open marker in the parsed text. */
  readonly startLine: number;
  /** 0-based line after the close marker (exclusive end). */
  readonly endLine: number;
  readonly ours: string;
  /** Common-ancestor text; present only for diff3/zdiff3 regions. */
  readonly base?: string;
  readonly theirs: string;
  readonly labels: ConflictLabels;
  readonly markers: ConflictMarkers;
  /** Present once the chunk is resolved, together with `result`. */
  readonly resolution?: ChunkResolution;
  /** The text that replaces the region in the merge result; present iff `resolution` is. */
  readonly result?: string;
}

/** Text outside any conflict region, verbatim. */
export interface ContextSegment {
  readonly kind: 'context';
  /** 0-based line where the segment starts in the parsed text. */
  readonly startLine: number;
  readonly text: string;
}

/** A piece of a conflicted file, in file order. */
export type ConflictSegment = ContextSegment | ConflictChunk;

/**
 * A parsed conflicted file. `segments` cover the whole text in order (concatenating them
 * reproduces it); `chunks` are the conflict segments in the same order (same objects).
 */
export interface ConflictFile {
  /** The style given to the parser, else `diff3` when any region has a base, else `merge`. */
  readonly style: ConflictStyle;
  /** Marker length the file was parsed with (git default 7, `conflict-marker-size` attribute). */
  readonly markerSize: number;
  /** Line endings of the parsed text (see `detectEol`). */
  readonly eol: EolStyle;
  readonly segments: readonly ConflictSegment[];
  readonly chunks: readonly ConflictChunk[];
}

/** Options of `parseConflicts`. */
export interface ParseConflictsOptions {
  /** Marker length (integer 1..64). Default 7. Lines with other lengths are content. */
  readonly markerSize?: number;
}

/** One line of a side, for `Resolve.pick` (`line` is 0-based within that side's text). */
export interface LinePick {
  readonly side: ConflictSide;
  readonly line: number;
}

/** Selects chunks: one index, several, or all (`undefined`). */
export type ChunkSelector = number | readonly number[] | undefined;
