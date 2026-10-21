/**
 * Golden tests (G): the porcelain parser against `git blame --porcelain` output recorded from
 * real git (2.43.0) on scripted repositories. `<case>.porcelain` is git's raw output,
 * `<case>.expected.json` the parsed hunks. `GOLDEN_RECORD=1` rewrites the expected files; review
 * the diff before committing.
 */
import { existsSync, readdirSync, readFileSync, writeFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

import { describe, expect, it } from 'vitest';

import { oneByteChunks, splitAt } from './__fixtures__/render.js';
import { BlamePorcelainParser } from './porcelain-parser.js';
import type { BlameHunk } from './types.js';

const root = join(dirname(fileURLToPath(import.meta.url)), '__golden__');
const recording = process.env['GOLDEN_RECORD'] === '1';

const folders = readdirSync(root).filter((f) => /^git-\d+\.\d+\.\d+$/.test(f));
const cases = folders.flatMap((folder) =>
  readdirSync(join(root, folder))
    .filter((f) => f.endsWith('.porcelain'))
    .map((f) => ({ folder, name: f.slice(0, -'.porcelain'.length) })),
);

function parseChunks(chunks: readonly Uint8Array[]): BlameHunk[] {
  const p = new BlamePorcelainParser();
  const out: BlameHunk[] = [];
  for (const c of chunks) out.push(...p.push(c));
  const tail = p.end();
  if (!tail.ok) throw new Error(tail.error.message.fallback);
  return [...out, ...tail.value];
}

describe('porcelain goldens', () => {
  it('has a corpus', () => {
    expect(cases.length).toBeGreaterThanOrEqual(8);
  });

  describe.each(cases)('$folder/$name', ({ folder, name }) => {
    const input = new Uint8Array(readFileSync(join(root, folder, `${name}.porcelain`)));
    const expectedPath = join(root, folder, `${name}.expected.json`);

    it('parses to the recorded hunks', () => {
      const r = new BlamePorcelainParser().parseAll(input);
      expect(r.ok).toBe(true);
      if (!r.ok) return;
      if (recording) writeFileSync(expectedPath, `${JSON.stringify(r.value, null, 2)}\n`);
      expect(existsSync(expectedPath)).toBe(true);
      expect(r.value).toEqual(JSON.parse(readFileSync(expectedPath, 'utf8')));
    });

    it('is invariant under 1-byte, 7-byte and halved chunks', () => {
      const whole = parseChunks([input]);
      expect(parseChunks(oneByteChunks(input))).toEqual(whole);
      const cuts = Array.from({ length: Math.ceil(input.length / 7) }, (_, i) => i * 7);
      expect(parseChunks(splitAt(input, cuts))).toEqual(whole);
      expect(parseChunks(splitAt(input, [input.length >> 1]))).toEqual(whole);
    });

    it('covers every line exactly once, in file order', () => {
      const hunks = parseChunks([input]);
      let next = 1;
      for (const h of hunks) {
        expect(h.finalStart).toBe(next);
        expect(h.lines).toHaveLength(h.lineCount);
        next += h.lineCount;
      }
    });
  });

  it('rename golden: old lines keep the old name, edited line has previous', () => {
    const h = JSON.parse(
      readFileSync(join(root, 'git-2.43.0', 'rename.expected.json'), 'utf8'),
    ) as BlameHunk[];
    expect(h.map((x) => [x.path, x.lineCount])).toEqual([
      ['old.txt', 4],
      ['new.txt', 1],
      ['old.txt', 15],
    ]);
    expect(h[1]?.previous?.path).toBe('new.txt');
  });
});
