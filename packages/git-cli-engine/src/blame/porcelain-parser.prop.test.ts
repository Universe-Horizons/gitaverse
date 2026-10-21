/** Properties of the porcelain parser: render/parse round trip and chunk invariance. */
import * as fc from 'fast-check';
import { describe, expect, it } from 'vitest';

import type { Oid, RepoRelativePath } from '@git-averse/domain';

import { oneByteChunks, renderPorcelain, splitAt, utf8 } from './__fixtures__/render.js';
import { BlamePorcelainParser } from './porcelain-parser.js';
import type { BlameHunk } from './types.js';

const hex = (n: number): fc.Arbitrary<string> => fc.stringMatching(new RegExp(`^[0-9a-f]{${n}}$`));

const text = (max = 12): fc.Arbitrary<string> =>
  fc.string({ unit: 'grapheme', maxLength: max }).filter((s) => !/[\n\0]/.test(s));

/** Header values must survive the line format: no LF, no leading/trailing space ambiguity. */
const headerText = text().map((s) => s.trim());

const person = fc.record({
  name: headerText.filter((s) => !s.includes('<') && !s.includes('>')),
  email: fc.stringMatching(/^[a-z0-9.@+-]{0,12}$/),
  time: fc.integer({ min: 0, max: 4_000_000_000 }),
  offsetMinutes: fc
    .tuple(fc.integer({ min: -14, max: 14 }), fc.integer({ min: 0, max: 59 }))
    .map(([h, m]) => (h < 0 ? h * 60 - m : h * 60 + m)),
});

const segment = fc
  .stringMatching(/^[A-Za-z0-9_ .-]{1,8}$/)
  .filter((s) => s !== '.' && s !== '..' && s === s.trim());
const path = fc
  .array(segment, { minLength: 1, maxLength: 3 })
  .map((s) => s.join('/') as RepoRelativePath);

interface Commit {
  oid: string;
  author: BlameHunk['author'];
  committer: BlameHunk['author'];
  summary: string;
  boundary: boolean;
  previous: { oid: string; path: RepoRelativePath } | undefined;
  path: RepoRelativePath;
}

const commit: fc.Arbitrary<Commit> = fc.record({
  oid: fc.oneof(hex(40), hex(64)),
  author: person,
  committer: person,
  summary: headerText,
  boundary: fc.boolean(),
  previous: fc.option(fc.record({ oid: hex(40), path }), { nil: undefined }),
  path,
});

const hunks: fc.Arbitrary<BlameHunk[]> = fc
  .tuple(
    fc.array(commit, { minLength: 1, maxLength: 4 }),
    fc.array(
      fc.record({
        c: fc.nat(3),
        orig: fc.integer({ min: 1, max: 5000 }),
        lines: fc.array(text(), { minLength: 1, maxLength: 5 }),
      }),
      { maxLength: 8 },
    ),
  )
  .map(([commits, entries]) => {
    let final = 1;
    return entries.map((e) => {
      const c = commits[e.c % commits.length]!;
      const h: BlameHunk = {
        oid: c.oid as Oid,
        finalStart: final,
        lineCount: e.lines.length,
        origStart: e.orig,
        path: c.path,
        author: c.author,
        committer: c.committer,
        summary: c.summary,
        ...(c.previous === undefined
          ? {}
          : { previous: { ...c.previous, oid: c.previous.oid as Oid } }),
        boundary: c.boundary,
        lines: e.lines,
      };
      final += e.lines.length;
      return h;
    });
  })
  // The first rendering of a commit defines its headers; later entries reuse them.
  .map((list) => {
    const first = new Map<string, BlameHunk>();
    return list.map((h) => {
      const f = first.get(h.oid);
      if (f === undefined) {
        first.set(h.oid, h);
        return h;
      }
      return {
        ...h,
        author: f.author,
        committer: f.committer,
        summary: f.summary,
        boundary: f.boundary,
        ...(f.previous === undefined ? {} : { previous: f.previous }),
      };
    });
  });

function parseChunks(chunks: readonly Uint8Array[]): BlameHunk[] {
  const p = new BlamePorcelainParser();
  const out: BlameHunk[] = [];
  for (const c of chunks) out.push(...p.push(c));
  const tail = p.end();
  if (!tail.ok) throw new Error(`parse failed: ${tail.error.message.fallback}`);
  out.push(...tail.value);
  return out;
}

describe('BlamePorcelainParser properties', () => {
  it('parse(render(x)) == x', () => {
    fc.assert(
      fc.property(hunks, (list) => {
        const r = new BlamePorcelainParser().parseAll(utf8(renderPorcelain(list)));
        expect(r.ok).toBe(true);
        if (r.ok) expect(r.value).toEqual(list);
      }),
      { numRuns: 200 },
    );
  });

  it('is invariant under arbitrary chunking', () => {
    fc.assert(
      fc.property(hunks, fc.array(fc.nat(2000), { maxLength: 30 }), (list, cuts) => {
        const bytes = utf8(renderPorcelain(list));
        expect(parseChunks(splitAt(bytes, cuts))).toEqual(list);
      }),
      { numRuns: 200 },
    );
  });

  it('is invariant under 1-byte chunks', () => {
    fc.assert(
      fc.property(hunks, (list) => {
        expect(parseChunks(oneByteChunks(utf8(renderPorcelain(list))))).toEqual(list);
      }),
      { numRuns: 60 },
    );
  });

  it('never throws on arbitrary bytes and reports either hunks or ParseError', () => {
    fc.assert(
      fc.property(fc.uint8Array({ maxLength: 400 }), (bytes) => {
        const r = new BlamePorcelainParser().parseAll(bytes);
        if (!r.ok) expect(r.error.code).toBe('ParseError');
      }),
      { numRuns: 300 },
    );
  });

  it('every strict prefix of a valid output fails or yields only whole hunks', () => {
    fc.assert(
      fc.property(hunks, fc.nat(100), (list, pct) => {
        const bytes = utf8(renderPorcelain(list));
        const cut = Math.floor((bytes.length * pct) / 100);
        const r = new BlamePorcelainParser().parseAll(bytes.subarray(0, cut));
        if (r.ok) {
          // Only a cut at an entry boundary succeeds, and then it is a prefix of the entries.
          expect(r.value).toEqual(list.slice(0, r.value.length));
        } else {
          expect(r.error.code).toBe('ParseError');
        }
      }),
      { numRuns: 200 },
    );
  });
});
