// Diff view-models: word-level highlights for paired -/+ runs and side-by-side rows.
import { segments, wordDiff } from '../data/demo';

import type { DiffLine, Segment } from './types';

/**
 * For each line index inside a hunk, the changed character range to highlight. Each run of
 * deletions is paired line by line with the run of additions that follows it.
 */
export function wordHighlights(lines: readonly DiffLine[]): Map<number, readonly [number, number]> {
  const out = new Map<number, readonly [number, number]>();
  for (let i = 0; i < lines.length; i++) {
    if (lines[i]?.[0] !== '-') continue;
    let j = i;
    while (j < lines.length && lines[j]?.[0] === '-') j++;
    let k = j;
    while (k < lines.length && lines[k]?.[0] === '+') k++;
    for (let m = 0; m < Math.min(j - i, k - j); m++) {
      const del = lines[i + m];
      const add = lines[j + m];
      if (!del || !add) continue;
      const [a, b] = wordDiff(del[3], add[3]);
      out.set(i + m, a);
      out.set(j + m, b);
    }
    i = k - 1;
  }
  return out;
}

export function lineSegments(line: DiffLine, hl: readonly [number, number] | undefined): Segment[] {
  const bg = line[0] === '+' ? 'var(--addHl)' : 'var(--delHl)';
  return segments(line[3], hl ? hl[0] : null, hl ? hl[1] : null, bg);
}

export interface SplitRow {
  readonly left: number | null;
  readonly right: number | null;
}

/**
 * Side-by-side pairing: context lines appear on both sides; a deletion run sits next to the
 * addition run that follows it. Values are line indexes into the hunk (null = empty cell).
 */
export function splitRows(lines: readonly DiffLine[]): SplitRow[] {
  const rows: SplitRow[] = [];
  for (let i = 0; i < lines.length; i++) {
    if (lines[i]?.[0] === ' ') {
      rows.push({ left: i, right: i });
      continue;
    }
    let j = i;
    while (j < lines.length && lines[j]?.[0] === '-') j++;
    let k = j;
    while (k < lines.length && lines[k]?.[0] === '+') k++;
    const n = Math.max(j - i, k - j);
    for (let m = 0; m < n; m++) {
      rows.push({ left: i + m < j ? i + m : null, right: j + m < k ? j + m : null });
    }
    i = k - 1;
  }
  return rows;
}
