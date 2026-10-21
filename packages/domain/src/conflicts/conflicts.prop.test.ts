import * as fc from 'fast-check';
import { describe, expect, it } from 'vitest';

import { unwrap } from './__fixtures__/build.js';
import { matchMarker } from './markers.js';

import {
  Resolve,
  assembleResult,
  hasMarkers,
  parseConflicts,
  renderConflicts,
  type ConflictFile,
} from './index.js';

const SIZE = 7;

/** True when `line` would be read as a marker of the default size (any kind). */
const isMarker = (line: string): boolean => matchMarker(line, 0, line.length, SIZE) !== undefined;

/** Lines that look like markers but are not (other sizes, other trailing characters). */
const lookalikes = fc.constantFrom(
  '<<<<<<<< eight',
  '<<<<<<x',
  '>>>>>>>>',
  '>>>>>>>x',
  '======== ',
  '======',
  '||||||||',
  ' <<<<<<< ',
  '<<<<<<<\ttab',
);

/** Any single line without LF/CR that is not a marker of the default size. */
const arbLine = fc
  .oneof(
    { weight: 5, arbitrary: fc.string({ unit: 'grapheme', maxLength: 12 }) },
    { weight: 1, arbitrary: lookalikes },
  )
  .map((s) => s.replace(/[\r\n]/g, ''))
  .filter((s) => !isMarker(s));
const arbLines = fc.array(arbLine, { maxLength: 5 });
/** Context may also hold stray separator/base/close markers (rerere reads them as content). */
const arbContextLine = fc.oneof(
  { weight: 6, arbitrary: arbLine },
  { weight: 1, arbitrary: fc.constantFrom('=======', '|||||||', '>>>>>>> stray', '>>>>>>>') },
);
const arbLabel = fc.option(
  fc.string({ unit: 'grapheme', maxLength: 10 }).map((s) => s.replace(/[\r\n]/g, '')),
  { nil: undefined },
);

interface Region {
  readonly kind: 'region';
  readonly ours: readonly string[];
  readonly base?: readonly string[];
  readonly theirs: readonly string[];
  readonly labels: readonly [string | undefined, string | undefined, string | undefined];
}
interface Context {
  readonly kind: 'context';
  readonly lines: readonly string[];
}
type Piece = Region | Context;

const arbRegion = (withBase: fc.Arbitrary<boolean>): fc.Arbitrary<Region> =>
  fc
    .record({
      ours: arbLines,
      base: arbLines,
      theirs: arbLines,
      hasBase: withBase,
      labels: fc.tuple(arbLabel, arbLabel, arbLabel),
    })
    .map(({ ours, base, theirs, hasBase, labels }) => ({
      kind: 'region' as const,
      ours,
      ...(hasBase ? { base } : {}),
      theirs,
      labels,
    }));

const arbContext: fc.Arbitrary<Context> = fc
  .array(arbContextLine, { minLength: 1, maxLength: 4 })
  .map((lines) => ({ kind: 'context' as const, lines }));

const arbDoc = (withBase: fc.Arbitrary<boolean>) =>
  fc.record({
    pieces: fc.array(fc.oneof(arbRegion(withBase), arbContext), { maxLength: 8 }),
    eol: fc.constantFrom('\n', '\r\n'),
    /** Drop the final line ending (only when the document ends with context). */
    trimEnd: fc.boolean(),
  });

interface Doc {
  readonly text: string;
  readonly ours: string;
  readonly theirs: string;
  readonly base: string;
  readonly regions: readonly Region[];
}

function build(d: { pieces: readonly Piece[]; eol: string; trimEnd: boolean }): Doc {
  const { eol } = d;
  const ls = (xs: readonly string[]): string => xs.map((l) => l + eol).join('');
  const marker = (ch: string, label: string | undefined): string =>
    ch.repeat(SIZE) + (label === undefined ? '' : ` ${label}`) + eol;
  let text = '';
  let ours = '';
  let theirs = '';
  let base = '';
  for (const p of d.pieces) {
    if (p.kind === 'context') {
      const c = ls(p.lines);
      text += c;
      ours += c;
      theirs += c;
      base += c;
      continue;
    }
    text +=
      marker('<', p.labels[0]) +
      ls(p.ours) +
      (p.base === undefined ? '' : marker('|', p.labels[1]) + ls(p.base)) +
      marker('=', undefined) +
      ls(p.theirs) +
      marker('>', p.labels[2]);
    ours += ls(p.ours);
    theirs += ls(p.theirs);
    base += ls(p.base ?? []);
  }
  const last = d.pieces.at(-1);
  if (d.trimEnd && last?.kind === 'context') {
    const cut = (s: string): string => s.slice(0, -eol.length);
    return {
      text: cut(text),
      ours: cut(ours),
      theirs: cut(theirs),
      base: cut(base),
      regions: d.pieces.filter((p): p is Region => p.kind === 'region'),
    };
  }
  return {
    text,
    ours,
    theirs,
    base,
    regions: d.pieces.filter((p): p is Region => p.kind === 'region'),
  };
}

const assembled = (r: ReturnType<typeof Resolve.takeOurs>): string =>
  unwrap(assembleResult(unwrap(r)));

describe('conflict model properties', () => {
  it('render∘parse is the identity and the parse recovers every region', () => {
    fc.assert(
      fc.property(arbDoc(fc.boolean()), (d) => {
        const doc = build(d);
        const f = unwrap(parseConflicts(doc.text));
        expect(renderConflicts(f)).toBe(doc.text);
        expect(f.chunks).toHaveLength(doc.regions.length);
        f.chunks.forEach((c, i) => {
          const r = doc.regions[i];
          expect(c.index).toBe(i);
          expect(c.ours).toBe(r?.ours.map((l) => l + d.eol).join(''));
          expect(c.theirs).toBe(r?.theirs.map((l) => l + d.eol).join(''));
          expect(c.base).toBe(r?.base?.map((l) => l + d.eol).join(''));
          expect(c.labels.ours).toBe(r?.labels[0]);
          expect(c.labels.theirs).toBe(r?.labels[2]);
          expect(c.labels.base).toBe(r?.base === undefined ? undefined : r.labels[1]);
        });
        expect(f.segments.filter((s) => s.kind === 'context').every((s) => s.text !== '')).toBe(
          true,
        );
      }),
    );
  });

  it('resolving every chunk to ours (theirs) gives the ours (theirs) side file', () => {
    fc.assert(
      fc.property(arbDoc(fc.boolean()), (d) => {
        const doc = build(d);
        const f = unwrap(parseConflicts(doc.text));
        expect(assembled(Resolve.takeOurs(f))).toBe(doc.ours);
        expect(assembled(Resolve.takeTheirs(f))).toBe(doc.theirs);
      }),
    );
  });

  it('resolving every diff3 chunk to base gives the base file', () => {
    fc.assert(
      fc.property(arbDoc(fc.constant(true)), (d) => {
        const doc = build(d);
        const f = unwrap(parseConflicts(doc.text, 'diff3'));
        expect(assembled(Resolve.takeBase(f))).toBe(doc.base);
      }),
    );
  });

  it('per-chunk resolutions compose: chunk-by-chunk equals all at once, in any order', () => {
    fc.assert(
      fc.property(arbDoc(fc.boolean()), fc.infiniteStream(fc.nat()), (d, picks) => {
        const f = unwrap(parseConflicts(build(d).text));
        const order = f.chunks.map((c) => c.index);
        const it = picks[Symbol.iterator]();
        for (let i = order.length - 1; i > 0; i--) {
          const j = (it.next().value ?? 0) % (i + 1);
          [order[i], order[j]] = [order[j] ?? 0, order[i] ?? 0];
        }
        let g: ConflictFile = f;
        for (const i of order) g = unwrap(Resolve.takeTheirs(g, i));
        expect(g).toEqual(unwrap(Resolve.takeTheirs(f)));
      }),
    );
  });

  it('reset∘resolve restores the parsed file; takeBoth and pick agree with the sides', () => {
    fc.assert(
      fc.property(
        arbDoc(fc.boolean()),
        fc.constantFrom('ours-first', 'theirs-first'),
        (d, order) => {
          const f = unwrap(parseConflicts(build(d).text));
          const both = unwrap(Resolve.takeBoth(f, order));
          expect(unwrap(Resolve.reset(both))).toEqual(f);
          both.chunks.forEach((c) => {
            expect(c.result).toBe(order === 'ours-first' ? c.ours + c.theirs : c.theirs + c.ours);
          });
          for (const c of f.chunks) {
            const lines = c.ours === '' ? 0 : c.ours.split('\n').length - 1;
            const picks = Array.from({ length: lines }, (_, line) => ({
              side: 'ours' as const,
              line,
            }));
            expect(unwrap(Resolve.pick(f, c.index, picks)).chunks[c.index]?.result).toBe(c.ours);
          }
        },
      ),
    );
  });

  it('a generated document has markers exactly when it has regions and no stray close marker', () => {
    fc.assert(
      fc.property(arbDoc(fc.boolean()), (d) => {
        const doc = build(d);
        const strayClose = d.pieces.some(
          (p) =>
            p.kind === 'context' &&
            p.lines.some((l) => matchMarker(l, 0, l.length, SIZE)?.kind === 'close'),
        );
        expect(hasMarkers(doc.text)).toBe(doc.regions.length > 0 || strayClose);
        const ours = unwrap(Resolve.takeOurs(unwrap(parseConflicts(doc.text))));
        expect(ours.chunks.every((c) => !hasMarkers(c.result ?? ''))).toBe(true);
      }),
    );
  });

  it('never throws on arbitrary marker-heavy text, and every successful parse is lossless', () => {
    const atom = fc.constantFrom(
      '<<<<<<<',
      '<<<<<<< a',
      '|||||||',
      '||||||| b',
      '=======',
      '>>>>>>>',
      '>>>>>>> c',
      'x',
      '',
      '\r',
      '<<<<<<<<',
    );
    fc.assert(
      fc.property(
        fc.array(atom, { maxLength: 30 }),
        fc.array(fc.constantFrom('\n', '\r\n'), { minLength: 30, maxLength: 30 }),
        fc.boolean(),
        fc.constantFrom(undefined, 'merge', 'diff3', 'zdiff3'),
        (atoms, eols, trim, style) => {
          let t = atoms.map((a, i) => a + (eols[i] ?? '\n')).join('');
          if (trim) t = t.replace(/\r?\n$/, '');
          const r = parseConflicts(t, style);
          if (r.ok) {
            expect(renderConflicts(r.value)).toBe(t);
            const all = Resolve.takeOurs(r.value);
            expect(all.ok).toBe(true);
          } else {
            expect(['ParseError']).toContain(r.error.code);
          }
        },
      ),
    );
  });
});
