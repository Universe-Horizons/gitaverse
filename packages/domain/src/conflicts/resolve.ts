import type { Result } from '@git-averse/kernel';
import { ok } from '@git-averse/kernel';

import { conflictArgumentError } from './errors.js';
import { lineSpans } from './markers.js';
import type {
  BothOrder,
  ChunkResolution,
  ChunkSelector,
  ConflictChunk,
  ConflictFile,
  ConflictSegment,
  ConflictSide,
  LinePick,
} from './types.js';

type ChunkResult = Result<{ resolution: ChunkResolution; result: string }>;

/** Copies `f` with the selected chunks replaced (Builder over the immutable file). */
function update(
  f: ConflictFile,
  selector: ChunkSelector,
  apply: (c: ConflictChunk) => Result<ConflictChunk>,
): Result<ConflictFile> {
  const wanted = selected(f, selector);
  if (!wanted.ok) return wanted;
  const replaced = new Map<number, ConflictChunk>();
  for (const c of f.chunks) {
    if (!wanted.value.has(c.index)) continue;
    const next = apply(c);
    if (!next.ok) return next;
    replaced.set(c.index, next.value);
  }
  const swap = (c: ConflictChunk): ConflictChunk => replaced.get(c.index) ?? c;
  const segments: ConflictSegment[] = f.segments.map((s) => (s.kind === 'conflict' ? swap(s) : s));
  return ok({ ...f, segments, chunks: f.chunks.map(swap) });
}

/** The chunk indices a selector names, validated. */
function selected(f: ConflictFile, selector: ChunkSelector): Result<ReadonlySet<number>> {
  if (selector === undefined) return ok(new Set(f.chunks.map((c) => c.index)));
  const list: readonly number[] = typeof selector === 'number' ? [selector] : selector;
  for (const i of list) {
    if (!Number.isInteger(i) || i < 0 || i >= f.chunks.length) {
      return conflictArgumentError(
        'conflicts.resolve.chunkIndex',
        'There is no conflict number {index} in this file ({count} conflicts).',
        { index: Number.isFinite(i) ? i : String(i), count: f.chunks.length },
      );
    }
  }
  return ok(new Set(list));
}

function resolved(c: ConflictChunk, r: ChunkResult): Result<ConflictChunk> {
  if (!r.ok) return r;
  return ok({ ...c, resolution: r.value.resolution, result: r.value.result });
}

function sideText(c: ConflictChunk, side: ConflictSide): Result<string> {
  if (side === 'ours') return ok(c.ours);
  if (side === 'theirs') return ok(c.theirs);
  if (c.base !== undefined) return ok(c.base);
  return conflictArgumentError(
    'conflicts.resolve.noBase',
    'The conflict on line {line} has no base version (the file uses the merge style).',
    { chunk: c.index, line: c.startLine + 1 },
  );
}

function takeSide(side: ConflictSide) {
  return (f: ConflictFile, chunk?: ChunkSelector): Result<ConflictFile> =>
    update(f, chunk, (c) => {
      const text = sideText(c, side);
      return resolved(c, text.ok ? ok({ resolution: { kind: side }, result: text.value }) : text);
    });
}

/** Line ending a chunk's close marker uses ('' when it ends the file without one). */
function closeEol(c: ConflictChunk): string {
  if (c.markers.close.endsWith('\r\n')) return '\r\n';
  return c.markers.close.endsWith('\n') ? '\n' : '';
}

/**
 * `text` ending in whole lines: a non-empty text without a final LF gets the close marker's line
 * ending; a text that ends in a lone CR (a CRLF cut before its LF) only gets the missing LF.
 */
function withFinalEol(text: string, c: ConflictChunk): string {
  if (text === '' || text.endsWith('\n')) return text;
  const eol = closeEol(c);
  return eol === '\r\n' && text.endsWith('\r') ? `${text}\n` : text + eol;
}

/** The lines of a side text, each with its own line ending. */
function linesOf(text: string): readonly string[] {
  const out: string[] = [];
  for (const s of lineSpans(text)) out.push(text.slice(s.start, s.end));
  return out;
}

/**
 * Quick-resolve operations. Each returns a new {@link ConflictFile} (the input is not changed)
 * with the selected chunks resolved; `chunk` selects one index, several, or all when omitted.
 * Resolving an already resolved chunk replaces its resolution.
 *
 * Errors: `InvalidArgument` for an index outside the file's chunks, `takeBase` on a chunk
 * without a base section, or a `pick` naming a line that does not exist. Nothing is applied
 * when any selected chunk fails.
 */
export const Resolve = {
  /** Takes the current ("ours") side. Resolving every chunk gives the ours file. */
  takeOurs: takeSide('ours'),
  /** Takes the incoming ("theirs") side. Resolving every chunk gives the theirs file. */
  takeTheirs: takeSide('theirs'),
  /** Takes the common-ancestor side (diff3/zdiff3 only). */
  takeBase: takeSide('base'),

  /** Keeps both sides, one after the other, in `order`. */
  takeBoth(f: ConflictFile, order: BothOrder, chunk?: ChunkSelector): Result<ConflictFile> {
    return update(f, chunk, (c) =>
      resolved(
        c,
        ok({
          resolution: { kind: 'both', order },
          result: order === 'ours-first' ? c.ours + c.theirs : c.theirs + c.ours,
        }),
      ),
    );
  },

  /**
   * Resolves one chunk with free text (the editable output pane). A non-empty text without a
   * final LF gets the line ending of the chunk's close marker, so the region stays whole lines
   * and the following content does not join its last line; nothing is added when the region
   * ended the file without a line ending.
   */
  custom(f: ConflictFile, chunk: number, text: string): Result<ConflictFile> {
    return update(f, chunk, (c) => {
      return resolved(c, ok({ resolution: { kind: 'custom' }, result: withFinalEol(text, c) }));
    });
  },

  /**
   * Resolves one chunk from individual lines of its sides, in the order given (the line
   * checkboxes of a merge tool). An empty list resolves the chunk to nothing.
   */
  pick(f: ConflictFile, chunk: number, picks: readonly LinePick[]): Result<ConflictFile> {
    return update(f, chunk, (c) => {
      const cache = new Map<ConflictSide, readonly string[]>();
      const parts: string[] = [];
      for (const p of picks) {
        const text = sideText(c, p.side);
        if (!text.ok) return text;
        let lines = cache.get(p.side);
        if (lines === undefined) {
          lines = linesOf(text.value);
          cache.set(p.side, lines);
        }
        const l = Number.isInteger(p.line) ? lines[p.line] : undefined;
        if (l === undefined) {
          return conflictArgumentError(
            'conflicts.resolve.pickLine',
            'Line {pick} of the {side} side does not exist in the conflict on line {line}.',
            {
              chunk: c.index,
              side: p.side,
              pick: Number.isFinite(p.line) ? p.line : String(p.line),
              line: c.startLine + 1,
            },
          );
        }
        parts.push(l);
      }
      return resolved(c, ok({ resolution: { kind: 'pick' }, result: parts.join('') }));
    });
  },

  /** Marks the selected chunks unresolved again. */
  reset(f: ConflictFile, chunk?: ChunkSelector): Result<ConflictFile> {
    return update(f, chunk, (c) => {
      const rest: ConflictChunk = {
        kind: c.kind,
        index: c.index,
        startLine: c.startLine,
        endLine: c.endLine,
        ours: c.ours,
        ...(c.base === undefined ? {} : { base: c.base }),
        theirs: c.theirs,
        labels: c.labels,
        markers: c.markers,
      };
      return ok(rest);
    });
  },
} as const;

/** Type of the {@link Resolve} object. */
export type ResolveApi = typeof Resolve;
