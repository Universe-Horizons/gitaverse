import * as fc from 'fast-check';
import { describe, expect, it } from 'vitest';

import type { DiffLine, FileDiff, Hunk, HunkSelection } from '../index.js';

import {
  arbCreateDeleteCase,
  arbDiffCase,
  arbDisjointPair,
  arbModifyCase,
  arbPlainModifyCase,
  arbSelection,
  changeIndices,
  wholeSelection,
  type DiffCase,
} from './__fixtures__/arb.js';
import { applyPatch, expectedAfter } from './__fixtures__/content.js';
import { isForward, makeHunk, positionsOf, selectTracked } from './hunk-ops.js';
import { parsePatch } from './parse-patch.js';
import { PatchAlgebra } from './patch-algebra.js';
import { patchModes, type PatchMode } from './types.js';

const reverseModes: readonly PatchMode[] = ['unstage', 'discard', 'revert'];

/** At least `n` runs (rare shapes such as a missing final newline need many), more if asked. */
function runs(n: number): { numRuns: number } {
  return { numRuns: Math.max(n, fc.readConfigureGlobal().numRuns ?? 100) };
}

function unwrap<T>(r: { ok: true; value: T } | { ok: false; error: { code: string } }): T {
  if (!r.ok) throw new Error(`expected Ok, got ${r.error.code}`);
  return r.value;
}

function changesSelected(file: FileDiff, sel: HunkSelection): boolean {
  return sel.hunks.some((e) => {
    const h = file.hunks[e.index];
    if (h === undefined) return false;
    const changes = changeIndices(h);
    return e.lines === undefined ? changes.length > 0 : e.lines.some((i) => changes.includes(i));
  });
}

const caseWithSelection = (arb: fc.Arbitrary<DiffCase>) =>
  arb.chain((c) => fc.tuple(fc.constant(c), arbSelection(c.file)));

function bodyCounts(h: Hunk): { old: number; new: number } {
  return {
    old: h.lines.filter((l) => l.kind !== 'add').length,
    new: h.lines.filter((l) => l.kind !== 'del').length,
  };
}

describe('PatchAlgebra properties', () => {
  it('reverse(reverse(p)) === p for rendered diffs and built patches', () => {
    fc.assert(
      fc.property(caseWithSelection(arbDiffCase), fc.constantFrom(...patchModes), ([c, sel], m) => {
        const rendered = PatchAlgebra.renderFileDiff(c.file);
        expect(unwrap(PatchAlgebra.reverse(unwrap(PatchAlgebra.reverse(rendered))))).toBe(rendered);
        const built = PatchAlgebra.build(c.file, sel, m);
        if (!built.ok) return;
        expect(unwrap(PatchAlgebra.reverse(unwrap(PatchAlgebra.reverse(built.value))))).toBe(
          built.value,
        );
      }),
      runs(500),
    );
  });

  it('selecting every line of a hunk gives the hunk back, in every mode', () => {
    fc.assert(
      fc.property(arbDiffCase, fc.constantFrom(...patchModes), (c, m) => {
        for (const h of c.file.hunks) {
          const all = h.lines.map((_, i) => i);
          expect(unwrap(PatchAlgebra.selectLines(h, all, m))).toEqual(h);
        }
      }),
      runs(500),
    );
  });

  it('a whole-file selection renders the diff itself (copies aside)', () => {
    fc.assert(
      fc.property(arbDiffCase, fc.constantFrom(...patchModes), (c, m) => {
        expect(unwrap(PatchAlgebra.build(c.file, wholeSelection(c.file), m))).toBe(
          PatchAlgebra.renderFileDiff(c.file),
        );
      }),
      runs(500),
    );
  });

  it('header counts match the body: recount, selectLines and every built hunk', () => {
    fc.assert(
      fc.property(caseWithSelection(arbDiffCase), fc.constantFrom(...patchModes), ([c, sel], m) => {
        for (const h of c.file.hunks) {
          expect(PatchAlgebra.recount(h)).toEqual(h);
          const picked = sel.hunks.find((e) => c.file.hunks[e.index] === h);
          const s = unwrap(PatchAlgebra.selectLines(h, picked?.lines ?? [], m));
          expect([s.header.oldLines, s.header.newLines]).toEqual([
            bodyCounts(s).old,
            bodyCounts(s).new,
          ]);
        }
        const built = PatchAlgebra.build(c.file, sel, m);
        if (!built.ok) return;
        // parsePatch rejects any hunk whose body does not match its counts.
        const parsed = unwrap(parsePatch(built.value));
        expect(parsed.files).toHaveLength(1);
      }),
      runs(500),
    );
  });

  it('a stage patch turns the old content into the old content plus exactly the selection', () => {
    fc.assert(
      fc.property(caseWithSelection(arbDiffCase), ([c, sel]) => {
        const built = PatchAlgebra.build(c.file, sel, 'stage');
        if (!changesSelected(c.file, sel)) {
          expect(built.ok).toBe(false);
          return;
        }
        const patch = unwrap(built);
        const after = applyPatch(c.old, patch);
        expect(after).toEqual(expectedAfter(c.file, c.old, sel, true));
        // The applied patch reverses cleanly on the result (what `--check --reverse` verifies).
        expect(applyPatch(after, patch, { reverse: true })).toEqual(c.old);
        expect(applyPatch(after, unwrap(PatchAlgebra.reverse(patch)))).toEqual(c.old);
      }),
      runs(500),
    );
  });

  it('unstage/discard/revert patches applied in reverse undo exactly the selection', () => {
    fc.assert(
      fc.property(
        caseWithSelection(arbDiffCase),
        fc.constantFrom(...reverseModes),
        ([c, sel], m) => {
          const built = PatchAlgebra.build(c.file, sel, m);
          if (!changesSelected(c.file, sel)) {
            expect(built.ok).toBe(false);
            return;
          }
          const patch = unwrap(built);
          const after = applyPatch(c.new, patch, { reverse: true });
          expect(after).toEqual(expectedAfter(c.file, c.new, sel, false));
          expect(applyPatch(c.new, unwrap(PatchAlgebra.reverse(patch)))).toEqual(after);
          expect(applyPatch(after, patch)).toEqual(c.new);
        },
      ),
      runs(500),
    );
  });

  it('applying two disjoint selections one after the other equals applying their union', () => {
    fc.assert(
      fc.property(
        arbPlainModifyCase.chain((c) => fc.tuple(fc.constant(c), arbDisjointPair(c.file))),
        ([c, [s1, s2]]) => {
          const union: HunkSelection = {
            path: c.file.path,
            hunks: s1.hunks.map((e, i) => ({
              index: e.index,
              lines: [...(e.lines ?? []), ...(s2.hunks[i]?.lines ?? [])],
            })),
          };
          const apply = (sel: HunkSelection, base = c.old) => {
            const r = PatchAlgebra.build(c.file, sel, 'stage');
            return r.ok ? applyPatch(base, r.value) : base;
          };
          const i1 = apply(s1);
          // The rest of the diff, from i1 to the new content, with the origin of every line.
          const residual = residualOf(c.file, s1);
          expect(applyPatch(i1, PatchAlgebra.renderFileDiff(residual.file))).toEqual(c.new);
          const s2r: HunkSelection = {
            path: c.file.path,
            hunks: residual.origins.map((origins, index) => ({
              index,
              lines: origins.flatMap((o, li) =>
                o.inS2 && residual.file.hunks[index]?.lines[li]?.kind !== 'context' ? [li] : [],
              ),
            })),
          };
          const r2 = PatchAlgebra.build(residual.file, s2r, 'stage');
          const i2 = r2.ok ? applyPatch(i1, r2.value) : i1;
          expect(i2).toEqual(apply(union));

          function residualOf(file: FileDiff, s: HunkSelection) {
            const hunks: Hunk[] = [];
            const origins: { inS2: boolean }[][] = [];
            let delta = 0;
            file.hunks.forEach((h, hi) => {
              const s1Lines = new Set(s.hunks.find((e) => e.index === hi)?.lines ?? []);
              const s2Lines = new Set(s2.hunks.find((e) => e.index === hi)?.lines ?? []);
              const complement = new Set(h.lines.flatMap((_, i) => (s1Lines.has(i) ? [] : [i])));
              const tracked = selectTracked(h, complement, false);
              const lines: DiffLine[] = tracked.map((t) => t.line);
              const { newPos } = positionsOf(h.header);
              const placed = makeHunk(lines, newPos + delta, newPos, h.header.section);
              delta += placed.header.oldLines - placed.header.newLines;
              hunks.push(placed);
              origins.push(tracked.map((t) => ({ inS2: s2Lines.has(t.origin) })));
            });
            return { file: { ...file, hunks }, origins };
          }
        },
      ),
      runs(500),
    );
  });

  it('splitting a hunk anywhere changes no built patch', () => {
    fc.assert(
      fc.property(
        caseWithSelection(arbModifyCase).chain(([c, sel]) =>
          fc.tuple(
            fc.constant(c),
            fc.constant(sel),
            fc.nat({ max: c.file.hunks.length - 1 }),
            fc.nat({ max: 40 }),
            fc.constantFrom(...patchModes),
          ),
        ),
        ([c, sel, hi, rawAt, m]) => {
          const h = c.file.hunks[hi];
          if (h === undefined) return;
          const at = rawAt % (h.lines.length + 1);
          const [a, b] = PatchAlgebra.splitHunk(h, at);
          expect([...a.lines, ...b.lines]).toEqual(h.lines);
          const hunks = [...c.file.hunks.slice(0, hi), a, b, ...c.file.hunks.slice(hi + 1)];
          const shift = (i: number) => (i > hi ? i + 1 : i);
          const mapped: HunkSelection = {
            path: sel.path,
            hunks: sel.hunks.flatMap((e) => {
              if (e.index !== hi) return [{ ...e, index: shift(e.index) }];
              const lines = e.lines ?? h.lines.map((_, i) => i);
              return [
                { index: hi, lines: lines.filter((i) => i < at) },
                { index: hi + 1, lines: lines.filter((i) => i >= at).map((i) => i - at) },
              ];
            }),
          };
          const original = PatchAlgebra.build(c.file, sel, m);
          const split = PatchAlgebra.build({ ...c.file, hunks }, mapped, m);
          expect(split).toEqual(original);
        },
      ),
      runs(500),
    );
  });

  it('new and deleted files: partial selections keep or drop the file-level header correctly', () => {
    fc.assert(
      fc.property(
        caseWithSelection(arbCreateDeleteCase),
        fc.constantFrom(...patchModes),
        ([c, sel], m) => {
          const built = PatchAlgebra.build(c.file, sel, m);
          if (!built.ok) return;
          const whole = c.file.hunks
            .flatMap(changeIndices)
            .every((i) => sel.hunks.some((e) => e.lines === undefined || e.lines.includes(i)));
          const creates = c.file.status === 'A';
          const keepsHeader = whole || (isForward(m) ? creates : !creates);
          expect(
            built.value.includes('new file mode') || built.value.includes('deleted file mode'),
          ).toBe(keepsHeader);
        },
      ),
      runs(500),
    );
  });
});
