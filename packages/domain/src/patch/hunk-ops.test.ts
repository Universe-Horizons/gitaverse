import { describe, expect, it } from 'vitest';

import type { DiffLine, Hunk } from '../index.js';

import { positionsOf } from './hunk-ops.js';
import { PatchAlgebra } from './patch-algebra.js';
import { patchModes } from './types.js';

const ctx = (text: string, oldNo: number, newNo: number): DiffLine => ({
  kind: 'context',
  text,
  oldNo,
  newNo,
});
const del = (text: string, oldNo: number): DiffLine => ({ kind: 'del', text, oldNo });
const add = (text: string, newNo: number): DiffLine => ({ kind: 'add', text, newNo });

/** `@@ -5,4 +5,5 @@ fn`: c, -d, +D, +X, e, -f, +F. */
const hunk: Hunk = {
  header: { oldStart: 5, oldLines: 4, newStart: 5, newLines: 5, section: 'fn' },
  lines: [
    ctx('c', 5, 5),
    del('d', 6),
    add('D', 6),
    add('X', 7),
    ctx('e', 7, 8),
    del('f', 8),
    add('F', 9),
  ],
};

function counts(h: Hunk): [number, number] {
  return [
    h.lines.filter((l) => l.kind !== 'add').length,
    h.lines.filter((l) => l.kind !== 'del').length,
  ];
}

describe('positionsOf', () => {
  it('uses start - 1 for a non-empty side and start for an empty one', () => {
    expect(positionsOf({ oldStart: 5, oldLines: 2, newStart: 7, newLines: 0 })).toEqual({
      oldPos: 4,
      newPos: 7,
    });
    expect(positionsOf({ oldStart: 0, oldLines: 0, newStart: 1, newLines: 3 })).toEqual({
      oldPos: 0,
      newPos: 0,
    });
    // A malformed start of 0 for a non-empty side is clamped instead of going negative.
    expect(positionsOf({ oldStart: 0, oldLines: 1, newStart: 0, newLines: 1 })).toEqual({
      oldPos: 0,
      newPos: 0,
    });
  });
});

describe('recount', () => {
  it('is the identity on a consistent hunk', () => {
    expect(PatchAlgebra.recount(hunk)).toEqual(hunk);
  });

  it('fixes wrong counts and line numbers from the body', () => {
    const broken: Hunk = {
      header: { oldStart: 5, oldLines: 99, newStart: 5, newLines: 1, section: 'fn' },
      lines: hunk.lines.map((l) => ({ kind: l.kind, text: l.text, oldNo: 1, newNo: 1 })),
    };
    expect(PatchAlgebra.recount(broken)).toEqual(hunk);
  });

  it('turns a side that becomes empty into the "line before" convention', () => {
    const r = PatchAlgebra.recount({
      header: { oldStart: 3, oldLines: 1, newStart: 3, newLines: 2 },
      lines: [add('x', 3), add('y', 4)],
    });
    expect(r.header).toEqual({ oldStart: 2, oldLines: 0, newStart: 3, newLines: 2 });
    expect(r.lines).toEqual([add('x', 3), add('y', 4)]);
  });

  it('keeps an empty-side start and gives an empty body empty counts', () => {
    expect(
      PatchAlgebra.recount({
        header: { oldStart: 0, oldLines: 0, newStart: 1, newLines: 1 },
        lines: [add('a', 1)],
      }).header,
    ).toEqual({ oldStart: 0, oldLines: 0, newStart: 1, newLines: 1 });
    expect(
      PatchAlgebra.recount({
        header: { oldStart: 4, oldLines: 2, newStart: 4, newLines: 2 },
        lines: [],
      }).header,
    ).toEqual({ oldStart: 3, oldLines: 0, newStart: 3, newLines: 0 });
  });

  it('keeps noNewline flags and drops an empty section', () => {
    const r = PatchAlgebra.recount({
      header: { oldStart: 1, oldLines: 1, newStart: 1, newLines: 1 },
      lines: [{ kind: 'context', text: 'a', noNewline: true }],
    });
    expect(r).toEqual({
      header: { oldStart: 1, oldLines: 1, newStart: 1, newLines: 1 },
      lines: [{ kind: 'context', text: 'a', oldNo: 1, newNo: 1, noNewline: true }],
    });
  });
});

describe('splitHunk', () => {
  it('splits at every boundary into two consecutive, consistent hunks', () => {
    for (let at = 0; at <= hunk.lines.length; at += 1) {
      const [a, b] = PatchAlgebra.splitHunk(hunk, at);
      expect([...a.lines, ...b.lines]).toEqual(hunk.lines);
      expect(a.lines).toHaveLength(at);
      expect([a.header.oldLines, a.header.newLines]).toEqual(counts(a));
      expect([b.header.oldLines, b.header.newLines]).toEqual(counts(b));
      expect(a.header.oldLines + b.header.oldLines).toBe(hunk.header.oldLines);
      expect(a.header.newLines + b.header.newLines).toBe(hunk.header.newLines);
      const pa = positionsOf(a.header);
      const pb = positionsOf(b.header);
      expect(pa).toEqual(positionsOf(hunk.header));
      expect(pb).toEqual({
        oldPos: pa.oldPos + a.header.oldLines,
        newPos: pa.newPos + a.header.newLines,
      });
      expect(a.header.section).toBe('fn');
      expect(b.header.section).toBeUndefined();
      expect(PatchAlgebra.recount(a)).toEqual(a);
      expect(PatchAlgebra.recount(b)).toEqual(b);
    }
  });

  it('gives exact headers at an inner boundary', () => {
    const [a, b] = PatchAlgebra.splitHunk(hunk, 4);
    expect(a.header).toEqual({ oldStart: 5, oldLines: 2, newStart: 5, newLines: 3, section: 'fn' });
    expect(b.header).toEqual({ oldStart: 7, oldLines: 2, newStart: 8, newLines: 2 });
  });

  it('clamps out-of-range positions', () => {
    expect(PatchAlgebra.splitHunk(hunk, -3)).toEqual(PatchAlgebra.splitHunk(hunk, 0));
    expect(PatchAlgebra.splitHunk(hunk, 1000)).toEqual(
      PatchAlgebra.splitHunk(hunk, hunk.lines.length),
    );
    const [, empty] = PatchAlgebra.splitHunk(hunk, 1000);
    expect(empty.lines).toEqual([]);
    expect(empty.header).toEqual({ oldStart: 8, oldLines: 0, newStart: 9, newLines: 0 });
  });

  it('asserts an integer position', () => {
    expect(() => PatchAlgebra.splitHunk(hunk, 1.5)).toThrow(/not an integer/);
    expect(() => PatchAlgebra.splitHunk(hunk, Number.NaN)).toThrow(/not an integer/);
  });
});

describe('selectLines', () => {
  it('stage keeps unselected deletions as context and drops unselected additions', () => {
    const r = PatchAlgebra.selectLines(hunk, [2], 'stage');
    expect(r).toEqual({
      ok: true,
      value: {
        header: { oldStart: 5, oldLines: 4, newStart: 5, newLines: 5, section: 'fn' },
        lines: [ctx('c', 5, 5), ctx('d', 6, 6), add('D', 7), ctx('e', 7, 8), ctx('f', 8, 9)],
      },
    });
  });

  it.each(['unstage', 'discard', 'revert'] as const)(
    '%s keeps unselected additions as context and drops unselected deletions',
    (mode) => {
      const r = PatchAlgebra.selectLines(hunk, [5], mode);
      expect(r).toEqual({
        ok: true,
        value: {
          header: { oldStart: 5, oldLines: 6, newStart: 5, newLines: 5, section: 'fn' },
          lines: [
            ctx('c', 5, 5),
            ctx('D', 6, 6),
            ctx('X', 7, 7),
            ctx('e', 8, 8),
            del('f', 9),
            ctx('F', 10, 9),
          ],
        },
      });
    },
  );

  it('selecting nothing leaves a hunk without changes', () => {
    for (const mode of patchModes) {
      const r = PatchAlgebra.selectLines(hunk, [], mode);
      if (!r.ok) throw new Error('expected Ok');
      expect(r.value.lines.every((l) => l.kind === 'context')).toBe(true);
    }
  });

  it('selecting every line gives the hunk back', () => {
    for (const mode of patchModes) {
      expect(PatchAlgebra.selectLines(hunk, [0, 1, 2, 3, 4, 5, 6], mode)).toEqual({
        ok: true,
        value: hunk,
      });
    }
  });

  it.each([[-1], [7], [0.5], [Number.POSITIVE_INFINITY]])('rejects position %s', (bad) => {
    const r = PatchAlgebra.selectLines(hunk, [1, bad], 'stage');
    expect(r.ok).toBe(false);
    if (!r.ok) {
      expect(r.error.code).toBe('InvalidArgument');
      expect(r.error.message.key).toBe('patch.lineOutOfRange');
      expect(r.error.details).toMatchObject({ line: bad, lines: 7 });
    }
  });

  it('repairs a "no newline" context line that is no longer last on the virtual side', () => {
    const h: Hunk = {
      header: { oldStart: 1, oldLines: 1, newStart: 1, newLines: 1 },
      lines: [
        { kind: 'del', text: 'a', oldNo: 1, noNewline: true },
        { kind: 'add', text: 'b', newNo: 1, noNewline: true },
      ],
    };
    // Stage only the addition: old "a" (no newline) becomes "a\nb" (no newline).
    const r = PatchAlgebra.selectLines(h, [1], 'stage');
    expect(r).toEqual({
      ok: true,
      value: {
        header: { oldStart: 1, oldLines: 1, newStart: 1, newLines: 2 },
        lines: [
          { kind: 'del', text: 'a', oldNo: 1, noNewline: true },
          { kind: 'add', text: 'a', newNo: 1 },
          { kind: 'add', text: 'b', newNo: 2, noNewline: true },
        ],
      },
    });
    // Discard only the deletion: new "b" (no newline) becomes "a\nb" (no newline).
    const d = PatchAlgebra.selectLines(h, [0], 'discard');
    expect(d).toEqual({
      ok: true,
      value: {
        header: { oldStart: 1, oldLines: 2, newStart: 1, newLines: 1 },
        lines: [
          { kind: 'del', text: 'a', oldNo: 1 },
          { kind: 'context', text: 'b', oldNo: 2, newNo: 1, noNewline: true },
        ],
      },
    });
  });

  it('splits a "no newline" context line followed by selected deletions (discard)', () => {
    const h: Hunk = {
      header: { oldStart: 1, oldLines: 2, newStart: 1, newLines: 1 },
      lines: [
        { kind: 'del', text: 'x', oldNo: 1 },
        { kind: 'add', text: 'y', newNo: 1, noNewline: true },
        { kind: 'del', text: 'z', oldNo: 2, noNewline: true },
      ],
    };
    // Real side is new = "y" (no newline). Unselected addition y becomes context, but the
    // selected deletions follow it on the old (virtual) side: y needs a newline there.
    const r = PatchAlgebra.selectLines(h, [0, 2], 'discard');
    if (!r.ok) throw new Error('expected Ok');
    expect(r.value.lines).toEqual([
      { kind: 'del', text: 'x', oldNo: 1 },
      { kind: 'del', text: 'y', oldNo: 2 },
      { kind: 'add', text: 'y', newNo: 1, noNewline: true },
      { kind: 'del', text: 'z', oldNo: 3, noNewline: true },
    ]);
  });
});
