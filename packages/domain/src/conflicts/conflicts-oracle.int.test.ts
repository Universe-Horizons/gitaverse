/**
 * Oracle tests against the git under test (isolated git-fixtures environment, never the user's
 * configuration):
 *
 * 1. The golden corpus recipes re-run live, so a new git version that writes markers
 *    differently fails here before anyone re-records the corpus.
 * 2. A property over random three-way inputs: `git merge-file` writes the conflicted file in each
 *    style; the parse must be lossless, find exactly as many regions as git reports, and
 *    resolving every region to ours / theirs must equal `merge-file --ours` / `--theirs`
 *    (git's own resolutions, which also merge non-conflicting changes). `--union` is not an
 *    oracle for `takeBoth`: xdiff computes it on differently refined regions.
 */
import { join } from 'node:path';

import * as fc from 'fast-check';
import { afterAll, beforeAll, describe, expect, it } from 'vitest';

import {
  RepoFixture,
  makeIsolatedGitEnv,
  type IsolatedGitEnv,
  type Repo,
} from '@git-averse/git-fixtures';

import { captureCase, corpus } from './__fixtures__/corpus.js';

import {
  Resolve,
  assembleResult,
  hasMarkers,
  parseConflicts,
  renderConflicts,
  type ConflictFile,
  type ConflictStyle,
} from './index.js';

const utf8 = new TextDecoder('utf-8', { fatal: true });
const RUNS = 40;
const ORACLE_TIMEOUT_MS = 180_000;

let env: IsolatedGitEnv;
let repo: Repo;

beforeAll(async () => {
  env = await makeIsolatedGitEnv();
  repo = await RepoFixture.in(env, { name: 'merge-file-oracle' }).build();
});

afterAll(async () => {
  await repo.dispose();
  await env.dispose();
});

function assembled(r: ReturnType<typeof Resolve.takeOurs>): string {
  if (!r.ok) throw new Error(r.error.message.fallback);
  const out = assembleResult(r.value);
  if (!out.ok) throw new Error(out.error.message.fallback);
  return out.value;
}

function parsedOrThrow(text: string, style: ConflictStyle, markerSize?: number): ConflictFile {
  const r = parseConflicts(text, style, markerSize === undefined ? {} : { markerSize });
  if (!r.ok) throw new Error(`${r.error.code}: ${r.error.message.fallback}`);
  return r.value;
}

describe('live corpus against the git under test', () => {
  it.each(corpus.map((c) => [c.name, c] as const))(
    '%s',
    async (_name, c) => {
      const captured = await captureCase(env, c);
      const text = utf8.decode(captured.conflicted);
      const f = parsedOrThrow(text, c.style, c.markerSize);
      expect(f.chunks.length).toBeGreaterThan(0);
      expect(renderConflicts(f)).toBe(text);
      expect(hasMarkers(text, c.markerSize)).toBe(true);
      const eol = (s: string): string => (s === '' || s.endsWith('\n') ? s : `${s}\n`);
      expect(assembled(Resolve.takeOurs(f))).toBe(eol(utf8.decode(captured.favorOurs)));
      expect(assembled(Resolve.takeTheirs(f))).toBe(eol(utf8.decode(captured.favorTheirs)));
    },
    60_000,
  );
});

/**
 * Small alphabet so that random edits collide into conflicts often. Lines that look like markers
 * of other sizes are content everywhere; an exact `=======` is content only on the theirs side
 * (an ours or base line equal to the separator is ambiguous by construction of the format).
 */
const arbLine = fc.constantFrom(
  'a',
  'b',
  'c',
  'd',
  'e',
  'ß',
  '日本',
  '',
  '  x',
  '<<<<<<<<',
  '>>>>>>',
);
const arbTheirsLine = fc.oneof(arbLine, fc.constantFrom('=======', '||||||| t', '==='));
const arbBase = fc.array(arbLine, { minLength: 0, maxLength: 14 });

interface Edit {
  at: number;
  del: number;
  ins: string[];
}
const arbEdits = (line: fc.Arbitrary<string>): fc.Arbitrary<Edit[]> =>
  fc.array(
    fc.record({
      at: fc.nat(16),
      del: fc.nat(3),
      ins: fc.array(line, { maxLength: 3 }),
    }),
    { maxLength: 4 },
  );

function applyEdits(base: readonly string[], edits: readonly Edit[]): string[] {
  const out = [...base];
  for (const e of edits) out.splice(Math.min(e.at, out.length), e.del, ...e.ins);
  return out;
}

const arbCase = fc.record({
  base: arbBase,
  ours: arbEdits(arbLine),
  theirs: arbEdits(arbTheirsLine),
  crlf: fc.boolean(),
  markerSize: fc.constantFrom(7, 7, 7, 3, 10),
});

async function mergeFile(
  args: readonly string[],
  dir: string,
): Promise<{ text: string; code: number }> {
  const r = await repo.git(
    ['merge-file', '-p', ...args, join(dir, 'ours'), join(dir, 'base'), join(dir, 'theirs')],
    { expectFail: true },
  );
  if (r.code < 0) throw new Error(`git merge-file failed: ${r.stderr}`);
  return { text: utf8.decode(r.stdout), code: r.code };
}

let caseCounter = 0;

describe('git merge-file oracle (property)', () => {
  it(
    'parse is lossless, counts git regions, and quick-resolve equals --ours/--theirs',
    async () => {
      await fc.assert(
        fc.asyncProperty(arbCase, async (c) => {
          const eol = c.crlf ? '\r\n' : '\n';
          const join_ = (ls: readonly string[]): string => ls.map((l) => l + eol).join('');
          const dir = `oracle-${String(caseCounter++)}`;
          await repo.writeFile(`${dir}/base`, join_(c.base));
          await repo.writeFile(`${dir}/ours`, join_(applyEdits(c.base, c.ours)));
          await repo.writeFile(`${dir}/theirs`, join_(applyEdits(c.base, c.theirs)));
          const abs = join(repo.path, dir);
          const size = [`--marker-size=${String(c.markerSize)}`];
          const labels = ['-L', 'HEAD', '-L', 'merged common ancestors', '-L', 'feature/x'];
          const favorOurs = (await mergeFile(['--ours', ...size], abs)).text;
          const favorTheirs = (await mergeFile(['--theirs', ...size], abs)).text;
          for (const style of ['merge', 'diff3', 'zdiff3'] as const) {
            const flag = style === 'merge' ? [] : [`--${style}`];
            const out = await mergeFile([...flag, ...size, ...labels], abs);
            const f = parsedOrThrow(out.text, style, c.markerSize);
            expect(renderConflicts(f)).toBe(out.text);
            expect(f.chunks.length).toBe(out.code);
            for (const ch of f.chunks) {
              expect(ch.labels.ours).toBe('HEAD');
              expect(ch.labels.theirs).toBe('feature/x');
              if (style !== 'merge') expect(ch.labels.base).toBe('merged common ancestors');
            }
            expect(assembled(Resolve.takeOurs(f))).toBe(favorOurs);
            expect(assembled(Resolve.takeTheirs(f))).toBe(favorTheirs);
            expect(hasMarkers(out.text, c.markerSize)).toBe(out.code > 0);
          }
        }),
        { numRuns: RUNS },
      );
    },
    ORACLE_TIMEOUT_MS,
  );
});
