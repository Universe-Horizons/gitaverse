/**
 * Test-only arbitraries for the patch algebra: consistent file diffs together with the old and
 * new content they describe, and selections over them. (`@git-averse/testing/arb` will offer
 * `unifiedDiff`/`hunkSelection`; it is built in a later wave, so this module carries its own.)
 *
 * Generated hunks follow git's conventions: line numbers and headers are consistent, every
 * change run lists deletions before additions, context separates hunks by at least one line, a
 * hunk without leading (trailing) context starts (ends) the file, and only the last line of a
 * side may lack its newline.
 */
import * as fc from 'fast-check';

import {
  unsafeRepoRelativePath,
  type DiffLine,
  type FileDiff,
  type Hunk,
  type HunkSelection,
  type RepoRelativePath,
} from '../../index.js';

import type { Content } from './content.js';

export interface DiffCase {
  readonly file: FileDiff;
  readonly old: Content;
  readonly new: Content;
}

const trickyTexts = [
  '',
  ' ',
  'a',
  'b',
  '-x',
  '+y',
  '--- a/file',
  '+++ b/file',
  '@@ -1 +1 @@',
  '\\ not a marker',
  'tab\there',
  'trailing space ',
  'ünïcödé 日本語',
  'emoji 😀',
  'x\r',
  '\r',
  'diff --git a/x b/x',
];

const lineText: fc.Arbitrary<string> = fc.oneof(
  { weight: 3, arbitrary: fc.constantFrom(...trickyTexts) },
  { weight: 1, arbitrary: fc.string({ maxLength: 12 }).map((s) => s.replaceAll('\n', '')) },
);

const pathNames = [
  'file.txt',
  'dir/sub/file.ts',
  'with space.txt',
  'dir with space/a b c',
  'ünïcödé/日本.txt',
  'quote"name',
  'back\\slash',
  'tab\tname',
  'new\nline',
  '-leading-dash',
  'a/b/c/d/e/f/g.md',
];

export const arbPath: fc.Arbitrary<RepoRelativePath> = fc
  .constantFrom(...pathNames)
  .map(unsafeRepoRelativePath);

interface Block {
  readonly dels: readonly string[];
  readonly adds: readonly string[];
}

interface HunkSpec {
  readonly gap: number;
  readonly lead: readonly string[];
  readonly blocks: readonly { readonly block: Block; readonly after: readonly string[] }[];
}

const block: fc.Arbitrary<Block> = fc
  .record({
    dels: fc.array(lineText, { maxLength: 3 }),
    adds: fc.array(lineText, { maxLength: 3 }),
  })
  .filter((b) => b.dels.length + b.adds.length > 0);

const ctx = (min: number): fc.Arbitrary<string[]> =>
  fc.array(lineText, { minLength: min, maxLength: 3 });

const hunkSpec = (first: boolean): fc.Arbitrary<HunkSpec> =>
  fc.record({
    gap: fc.integer({ min: first ? 0 : 1, max: 3 }),
    lead: ctx(1),
    blocks: fc.array(fc.record({ block, after: ctx(1) }), { minLength: 1, maxLength: 3 }),
  });

type Item =
  | { readonly kind: 'same'; readonly text: string; readonly inHunk: number | null }
  | { readonly kind: 'del' | 'add'; readonly text: string; readonly inHunk: number };

interface Layout {
  readonly items: readonly Item[];
  readonly hunkCount: number;
}

const layout: fc.Arbitrary<Layout> = fc
  .record({
    first: hunkSpec(true),
    rest: fc.array(hunkSpec(false), { maxLength: 3 }),
    atStart: fc.boolean(),
    atEnd: fc.integer({ min: 0, max: 2 }).map((n) => n > 0),
    tail: fc.array(lineText, { minLength: 1, maxLength: 2 }),
  })
  .map(({ first, rest, atStart, atEnd, tail }) => {
    const specs = [first, ...rest];
    const out: Item[] = [];
    let gapCounter = 0;
    specs.forEach((s, hi) => {
      const lead = hi === 0 && atStart ? [] : s.lead;
      const gap = hi === 0 && atStart ? 0 : s.gap;
      for (let g = 0; g < gap; g += 1) {
        out.push({ kind: 'same', text: `gap ${String((gapCounter += 1))}`, inHunk: null });
      }
      for (const t of lead) out.push({ kind: 'same', text: t, inHunk: hi });
      s.blocks.forEach((b, bi) => {
        for (const t of b.block.dels) out.push({ kind: 'del', text: t, inHunk: hi });
        for (const t of b.block.adds) out.push({ kind: 'add', text: t, inHunk: hi });
        const last = hi === specs.length - 1 && bi === s.blocks.length - 1;
        const after = last && atEnd ? [] : b.after;
        for (const t of after) out.push({ kind: 'same', text: t, inHunk: hi });
      });
    });
    if (!atEnd) for (const t of tail) out.push({ kind: 'same', text: `tail ${t}`, inHunk: null });
    return { items: out, hunkCount: specs.length };
  });

function lastIndex(items: readonly Item[], side: 'old' | 'new'): number {
  for (let i = items.length - 1; i >= 0; i -= 1) {
    const k = items[i]?.kind;
    if (k === 'same' || k === (side === 'old' ? 'del' : 'add')) return i;
  }
  return -1;
}

function hunksOf(items: readonly Item[], hunkCount: number, nnOld: number, nnNew: number): Hunk[] {
  const hunks: Hunk[] = [];
  let o = 0;
  let n = 0;
  let current: { lines: DiffLine[]; oldPos: number; newPos: number; id: number } | null = null;
  const close = (): void => {
    if (current === null) return;
    let oc = 0;
    let nc = 0;
    for (const l of current.lines) {
      if (l.kind !== 'add') oc += 1;
      if (l.kind !== 'del') nc += 1;
    }
    hunks.push({
      header: {
        oldStart: oc === 0 ? current.oldPos : current.oldPos + 1,
        oldLines: oc,
        newStart: nc === 0 ? current.newPos : current.newPos + 1,
        newLines: nc,
        ...(current.id % 2 === 0 ? {} : { section: `function f${String(current.id)}()` }),
      },
      lines: current.lines,
    });
    current = null;
  };
  items.forEach((it, i) => {
    if (it.inHunk === null) {
      close();
    } else if (current?.id !== it.inHunk) {
      close();
      current = { lines: [], oldPos: o, newPos: n, id: it.inHunk };
    }
    const nn = (it.kind !== 'add' && i === nnOld) || (it.kind !== 'del' && i === nnNew);
    const line: DiffLine = {
      kind: it.kind === 'same' ? 'context' : it.kind,
      text: it.text,
      ...(it.kind === 'add' ? {} : { oldNo: o + 1 }),
      ...(it.kind === 'del' ? {} : { newNo: n + 1 }),
      ...(nn ? { noNewline: true } : {}),
    };
    if (it.kind !== 'add') o += 1;
    if (it.kind !== 'del') n += 1;
    if (current !== null) current.lines.push(line);
  });
  close();
  if (hunks.length !== hunkCount) throw new Error('arb: hunk count mismatch');
  return hunks;
}

function contentOfSide(items: readonly Item[], side: 'old' | 'new', eofNewline: boolean): Content {
  const lines = items
    .filter((i) => i.kind === 'same' || i.kind === (side === 'old' ? 'del' : 'add'))
    .map((i) => i.text);
  return { lines, eofNewline: lines.length === 0 ? true : eofNewline };
}

function eolOf(hunks: readonly Hunk[]): FileDiff['eol'] {
  const all = hunks.flatMap((h) => h.lines);
  const cr = all.filter((l) => l.text.endsWith('\r')).length;
  if (cr === 0) return 'lf';
  return cr === all.length ? 'crlf' : 'mixed';
}

function caseOf(
  items: readonly Item[],
  hunkCount: number,
  oldNl: boolean,
  newNl: boolean,
  meta: Omit<FileDiff, 'hunks' | 'eol' | 'noNewlineAtEof' | 'binary' | 'truncated'>,
): DiffCase {
  const lo = lastIndex(items, 'old');
  const ln = lastIndex(items, 'new');
  // A line shared by both sides at the end has the same newline state on both; a shared line
  // that is last on one side only is followed by more lines on the other, so it has a newline.
  const shared = (i: number): boolean => items[i]?.kind === 'same';
  const oldEol = (shared(lo) && lo !== ln) || oldNl;
  const newEol = lo === ln && lo !== -1 ? oldEol : (shared(ln) && lo !== ln) || newNl;
  const hunks = hunksOf(items, hunkCount, oldEol ? -1 : lo, newEol ? -1 : ln);
  const additions = items.filter((i) => i.kind === 'add').length;
  const deletions = items.filter((i) => i.kind === 'del').length;
  return {
    file: {
      ...meta,
      additions,
      deletions,
      binary: false,
      truncated: false,
      hunks,
      eol: eolOf(hunks),
      noNewlineAtEof: {
        old: hunks.some((h) => h.lines.some((l) => l.kind !== 'add' && l.noNewline === true)),
        new: hunks.some((h) => h.lines.some((l) => l.kind !== 'del' && l.noNewline === true)),
      },
    },
    old: contentOfSide(items, 'old', oldEol),
    new: contentOfSide(items, 'new', newEol),
  };
}

const crlfMap =
  (crlf: boolean) =>
  (items: readonly Item[]): Item[] =>
    crlf
      ? items.map((i) => (i.text.endsWith('\r') ? i : { ...i, text: `${i.text}\r` }))
      : [...items];

/** A modification (status M, optionally with a mode change or as a rename). */
export const arbModifyCase: fc.Arbitrary<DiffCase> = fc
  .record({
    layout,
    oldNl: fc.boolean(),
    newNl: fc.boolean(),
    crlf: fc.boolean(),
    path: arbPath,
    variant: fc.constantFrom('plain', 'plain', 'mode', 'rename'),
  })
  .map(({ layout: l, oldNl, newNl, crlf, path, variant }) => {
    const items = crlfMap(crlf)(l.items);
    const meta =
      variant === 'rename'
        ? {
            path,
            origPath: unsafeRepoRelativePath(`renamed from/${path}`),
            status: 'R' as const,
            similarity: 87,
            modeOld: '100644',
            modeNew: '100644',
          }
        : {
            path,
            status: 'M' as const,
            modeOld: '100644',
            modeNew: variant === 'mode' ? '100755' : '100644',
          };
    return caseOf(items, l.hunkCount, oldNl, newNl, meta);
  });

/** Plain modifications only (status M, no mode change). */
export const arbPlainModifyCase: fc.Arbitrary<DiffCase> = fc
  .record({ layout, oldNl: fc.boolean(), newNl: fc.boolean(), crlf: fc.boolean(), path: arbPath })
  .map(({ layout: l, oldNl, newNl, crlf, path }) =>
    caseOf(crlfMap(crlf)(l.items), l.hunkCount, oldNl, newNl, {
      path,
      status: 'M',
      modeOld: '100644',
      modeNew: '100644',
    }),
  );

/** A new (A) or deleted (D) file: one hunk with only additions or only deletions. */
export const arbCreateDeleteCase: fc.Arbitrary<DiffCase> = fc
  .record({
    lines: fc.array(lineText, { minLength: 1, maxLength: 8 }),
    nl: fc.boolean(),
    create: fc.boolean(),
    path: arbPath,
  })
  .map(({ lines, nl, create, path }) => {
    const kind = create ? ('add' as const) : ('del' as const);
    const items: Item[] = lines.map((text) => ({ kind, text, inHunk: 0 }));
    return create
      ? caseOf(items, 1, true, nl, { path, status: 'A', modeNew: '100644' })
      : caseOf(items, 1, nl, true, { path, status: 'D', modeOld: '100644' });
  });

export const arbDiffCase: fc.Arbitrary<DiffCase> = fc.oneof(
  { weight: 4, arbitrary: arbModifyCase },
  { weight: 1, arbitrary: arbCreateDeleteCase },
);

/** Positions of the change lines of a hunk. */
export function changeIndices(h: Hunk): number[] {
  return h.lines.flatMap((l, i) => (l.kind === 'context' ? [] : [i]));
}

/** A selection over `file`: each hunk unselected, whole, or a subset of its lines. */
export function arbSelection(file: FileDiff): fc.Arbitrary<HunkSelection> {
  const perHunk = file.hunks.map((h, index) =>
    fc.oneof(
      fc.constant(null),
      fc.constant({ index }),
      fc.subarray(h.lines.map((_, i) => i)).map((lines) => ({ index, lines })),
    ),
  );
  return fc.tuple(...perHunk).map((entries) => ({
    path: file.path,
    hunks: entries.filter((e) => e !== null),
  }));
}

/** Two disjoint selections of change lines, as line sets per hunk. */
export function arbDisjointPair(
  file: FileDiff,
): fc.Arbitrary<readonly [HunkSelection, HunkSelection]> {
  const perHunk = file.hunks.map((h) =>
    fc.array(fc.constantFrom(0, 1, 2), {
      minLength: h.lines.length,
      maxLength: h.lines.length,
    }),
  );
  return fc.tuple(...perHunk).map((assign) => {
    const sel = (which: number): HunkSelection => ({
      path: file.path,
      hunks: assign.map((a, index) => ({
        index,
        lines: a.flatMap((v, i) => (v === which ? [i] : [])),
      })),
    });
    return [sel(1), sel(2)] as const;
  });
}

/** Every change line of every hunk. */
export function wholeSelection(file: FileDiff): HunkSelection {
  return { path: file.path, hunks: file.hunks.map((_, index) => ({ index })) };
}
