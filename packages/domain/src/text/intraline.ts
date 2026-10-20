/** Pairs deleted and added lines inside a change block and word-diffs each pair. */

import { wordDiff, type WordDiffSegment } from './word-diff.js';

/** Structural subset of the domain `DiffLine` that intraline pairing needs. */
export interface IntralineInputLine {
  readonly kind: 'context' | 'add' | 'del';
  readonly text: string;
}

export interface IntralinePair {
  /** Index of the deleted line in the input array. */
  readonly delIndex: number;
  /** Index of the added line in the input array. */
  readonly addIndex: number;
  /** Word diff from the deleted text to the added text. */
  readonly segments: readonly WordDiffSegment[];
  /** Share (0..1) of the combined text that is unchanged; callers may skip low-similarity pairs. */
  readonly similarity: number;
}

function similarityOf(segments: readonly WordDiffSegment[]): number {
  let equal = 0;
  let total = 0;
  for (const s of segments) {
    total += s.text.length * (s.kind === 'equal' ? 2 : 1);
    if (s.kind === 'equal') equal += s.text.length * 2;
  }
  return total === 0 ? 1 : equal / total;
}

/**
 * For every maximal run of `del` lines immediately followed by a run of `add` lines, pairs the i-th deletion with the
 * i-th addition (surplus lines stay unpaired). Context lines and add-before-del orderings end a block.
 */
export function intralineDiff(lines: readonly IntralineInputLine[]): readonly IntralinePair[] {
  const pairs: IntralinePair[] = [];
  let i = 0;
  while (i < lines.length) {
    if (lines[i]?.kind !== 'del') {
      i += 1;
      continue;
    }
    const delStart = i;
    while (lines[i]?.kind === 'del') i += 1;
    const addStart = i;
    while (lines[i]?.kind === 'add') i += 1;
    const count = Math.min(addStart - delStart, i - addStart);
    for (let j = 0; j < count; j += 1) {
      const del = lines[delStart + j];
      const add = lines[addStart + j];
      if (del === undefined || add === undefined) continue;
      const segments = wordDiff(del.text, add.text);
      pairs.push({
        delIndex: delStart + j,
        addIndex: addStart + j,
        segments,
        similarity: similarityOf(segments),
      });
    }
  }
  return pairs;
}
