/**
 * Golden corpus (ADR-0003 layer G): conflicted files exactly as git wrote them for every marker
 * style and for merges, rebases, cherry-picks, stash applies, renames, criss-cross histories,
 * CRLF, unicode, custom marker sizes and missing final newlines (see `__fixtures__/corpus.ts`).
 *
 * Each case checks the parsed model against `<case>.expected.json`, and three invariants against
 * the recorded bytes: render∘parse is the identity, and resolving every chunk to ours (theirs)
 * gives what `git merge-file --ours` (`--theirs`) computes from the same index stages.
 *
 * Re-record with `GOLDEN_RECORD=1 npx vitest run --project domain packages/domain/src/conflicts`.
 */
import { afterAll, describe, expect, it } from 'vitest';

import { makeIsolatedGitEnv, type IsolatedGitEnv } from '@git-averse/git-fixtures';
import { isRecordingGolden, recordGolden, verifyGolden } from '@git-averse/testing';

import { captureCase, corpus, type CapturedCase, type CorpusCase } from './__fixtures__/corpus.js';
import { summarize } from './__fixtures__/summary.js';

import { Resolve, assembleResult, parseConflicts, renderConflicts, sideLabels } from './index.js';

const utf8 = new TextDecoder('utf-8', { fatal: true });

/**
 * Git always ends a side with a line ending inside a region, so a side whose file lacks the final
 * newline cannot be told apart in the conflicted text: the model's result then has one (git's
 * `merge-file --ours` knows better because it reads the side file itself).
 */
function withFinalEol(s: string): string {
  return s === '' || s.endsWith('\n') ? s : `${s}\n`;
}

let env: IsolatedGitEnv | undefined;
afterAll(async () => {
  await env?.dispose();
});

async function inputs(c: CorpusCase): Promise<{ text: string; ours: string; theirs: string }> {
  let captured: CapturedCase | undefined;
  const live = async (): Promise<CapturedCase> => {
    env ??= await makeIsolatedGitEnv();
    captured ??= await captureCase(env, c);
    return captured;
  };
  const text = await recordGolden(c.name, async () => (await live()).conflicted);
  const ours = await recordGolden(`${c.name}.ours`, async () => (await live()).favorOurs);
  const theirs = await recordGolden(`${c.name}.theirs`, async () => (await live()).favorTheirs);
  return { text: utf8.decode(text), ours: utf8.decode(ours), theirs: utf8.decode(theirs) };
}

describe('conflict corpus recorded from git', () => {
  it.each(corpus.map((c) => [c.name, c] as const))(
    '%s',
    async (_name, c) => {
      const { text, ours, theirs } = await inputs(c);
      const parsed = parseConflicts(
        text,
        c.style,
        c.markerSize === undefined ? {} : { markerSize: c.markerSize },
      );
      if (!parsed.ok) throw new Error(parsed.error.message.fallback);
      const f = parsed.value;
      expect(f.chunks.length).toBeGreaterThan(0);
      expect(renderConflicts(f)).toBe(text);

      const allOurs = Resolve.takeOurs(f);
      const allTheirs = Resolve.takeTheirs(f);
      if (!allOurs.ok || !allTheirs.ok) throw new Error('resolve failed');
      expect(assembleResult(allOurs.value)).toEqual({ ok: true, value: withFinalEol(ours) });
      expect(assembleResult(allTheirs.value)).toEqual({ ok: true, value: withFinalEol(theirs) });

      verifyGolden(c.name, {
        ...summarize(f),
        sideLabels: sideLabels(f, c.paths === undefined ? {} : { paths: c.paths }),
      });
    },
    isRecordingGolden() ? 120_000 : 5_000,
  );
});
