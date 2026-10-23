// 3-pane merge tool: which side(s) of each conflict land in the output.
import type { MergeBlock, MergeConflict } from './types';

export interface ConflictChoice {
  /** Take the current (ours) side. */
  readonly c: boolean;
  /** Take the incoming (theirs) side. */
  readonly i: boolean;
}

export type MergeChoices = Readonly<Record<MergeConflict['id'], ConflictChoice>>;

export const NO_CHOICES: MergeChoices = { h1: { c: false, i: false }, h2: { c: false, i: false } };

export function takeAll(side: 'c' | 'i'): MergeChoices {
  const choice: ConflictChoice = { c: side === 'c', i: side === 'i' };
  return { h1: choice, h2: choice };
}

export function isConflict(b: MergeBlock): b is MergeConflict {
  return 'id' in b;
}

export function unresolvedCount(blocks: readonly MergeBlock[], choices: MergeChoices): number {
  return blocks.filter(isConflict).filter((b) => !choices[b.id].c && !choices[b.id].i).length;
}

export type OutputKind = 'context' | 'taken' | 'marker' | 'conflict';

export interface OutputLine {
  /** Line number in the result, or null inside an unresolved conflict. */
  readonly n: number | null;
  readonly t: string;
  readonly kind: OutputKind;
}

/** The merged file: context, chosen sides, and conflict markers where nothing was chosen. */
export function mergeOutput(
  blocks: readonly MergeBlock[],
  choices: MergeChoices,
  ours: string,
  theirs: string,
): OutputLine[] {
  const out: OutputLine[] = [];
  let n = 1;
  for (const b of blocks) {
    if (!isConflict(b)) {
      for (const t of b.ctx) out.push({ n: n++, t, kind: 'context' });
      continue;
    }
    const m = choices[b.id];
    if (!m.c && !m.i) {
      out.push({ n: null, t: `<<<<<<< ${ours}`, kind: 'marker' });
      for (const t of b.cur) out.push({ n: null, t, kind: 'conflict' });
      out.push({ n: null, t: '=======', kind: 'marker' });
      for (const t of b.inc) out.push({ n: null, t, kind: 'conflict' });
      out.push({ n: null, t: `>>>>>>> ${theirs}`, kind: 'marker' });
      continue;
    }
    if (m.c) for (const t of b.cur) out.push({ n: n++, t, kind: 'taken' });
    if (m.i) for (const t of b.inc) out.push({ n: n++, t, kind: 'taken' });
  }
  return out;
}
