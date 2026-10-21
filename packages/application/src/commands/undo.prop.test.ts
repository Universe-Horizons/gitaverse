/**
 * Model-based property test of undo/redo: random sequences of sample commands, undo, redo and
 * external changes, checked against `observableState` per `undoGuarantees` (refs and HEAD always,
 * the index when captured; worktree files are only guaranteed from backups and are covered by the
 * unit and integration tests).
 *
 * The model keeps, per journaled command, the observable keys before and after it. Undo must
 * either refuse with `UndoConflict` (when a key the command changed no longer has its
 * post-command value) and change nothing, or set exactly the changed keys back; redo is the
 * mirror image.
 */
import * as fc from 'fast-check';
import { describe, expect, it } from 'vitest';

import type { ObservableState } from '@git-averse/git-fixtures';
import { arb, type ModelCommand } from '@git-averse/testing/arb';

import { makeHarness, type Harness } from './__fixtures__/harness.js';
import { undoGuarantees } from './guarantees.js';
import { undoRefName } from './snapshot-store.js';
import type { CommandKind } from './types.js';

type Keys = ReadonlyMap<string, string>;

/** HEAD as `transition` compares it, the index, and every ref but our own. */
function keysOf(s: ObservableState): Keys {
  const out = new Map<string, string>();
  out.set(
    'HEAD',
    s.head.kind === 'detached'
      ? `detached ${s.head.oid ?? ''}`
      : `${s.head.kind} ${s.head.ref ?? ''}`,
  );
  out.set('INDEX', s.index.join('\n'));
  for (const [name, oid] of Object.entries(s.refs))
    if (name !== undoRefName) out.set(`ref:${name}`, oid);
  return out;
}

function changed(a: Keys, b: Keys): string[] {
  const all = new Set([...a.keys(), ...b.keys()]);
  return [...all].filter((k) => a.get(k) !== b.get(k));
}

function apply(current: Keys, from: Keys, keys: readonly string[]): Map<string, string> {
  const out = new Map(current);
  for (const k of keys) {
    const v = from.get(k);
    if (v === undefined) out.delete(k);
    else out.set(k, v);
  }
  return out;
}

interface ModelEntry {
  readonly type: CommandKind;
  readonly before: Keys;
  readonly after: Keys;
  status: 'done' | 'undone';
}

type Step =
  | ModelCommand
  | { readonly type: 'external'; readonly ref: string; readonly to: 'head' | 'first' | 'delete' };

/** One model command (the testing package exposes sequences only). */
const arbModelCommand: fc.Arbitrary<ModelCommand> = arb
  .commandSequence(1)
  .filter((a) => a.length === 1)
  .map((a) => a[0] ?? { type: 'undo' });

const arbStep: fc.Arbitrary<Step> = fc.oneof(
  { weight: 6, arbitrary: arbModelCommand },
  { weight: 3, arbitrary: fc.constant({ type: 'undo' as const }) },
  { weight: 2, arbitrary: fc.constant({ type: 'redo' as const }) },
  {
    weight: 2,
    arbitrary: fc.record({
      type: fc.constant('external' as const),
      ref: fc.constantFrom('refs/heads/main', 'refs/heads/feature', 'refs/tags/v1'),
      to: fc.constantFrom('head' as const, 'first' as const, 'delete' as const),
    }),
  },
);

/** Maps a model command onto a sample handler's spec; `undefined` for kinds not sampled here. */
function specOf(c: ModelCommand): { type: CommandKind; params: unknown } | undefined {
  switch (c.type) {
    case 'commit':
      return { type: 'commit', params: { message: c.message || 'm', files: c.files } };
    case 'stage':
      return { type: 'stage', params: { files: c.files } };
    case 'branch.create':
    case 'branch.delete':
    case 'tag.create':
    case 'tag.delete':
      return { type: c.type, params: { name: c.name } };
    case 'reset':
      return { type: 'reset', params: { mode: c.mode, steps: c.steps } };
    case 'checkout':
    case 'stash.push':
    case 'stash.pop':
    case 'undo':
    case 'redo':
      return undefined;
  }
}

function code(r: { ok: boolean; error?: { code: string } }): string | undefined {
  return r.ok ? undefined : r.error?.code;
}

/** What the generated sequences exercised (asserted below, so the property cannot pass vacuously). */
const seen = { runs: 0, undos: 0, redos: 0, conflicts: 0, refused: 0 };

async function check(steps: readonly Step[]): Promise<void> {
  const h: Harness = await makeHarness();
  try {
    const first = h.fake.commitFiles({ 'README.md': 'hello\n', 'src/a.ts': 'a\n' });
    const model: ModelEntry[] = [];
    const now = (): Keys => keysOf(h.fake.observable());
    for (const step of steps) {
      if (step.type === 'external') {
        const target = step.to === 'first' ? first : h.fake.headOid();
        if (step.to === 'delete' || target === undefined) h.fake.refs.delete(step.ref);
        else h.fake.refs.set(step.ref, target);
        continue;
      }
      if (step.type === 'undo') {
        const before = now();
        const top = [...model].reverse().find((e) => e.status === 'done');
        const r = await h.runner.undo();
        if (top === undefined) {
          expect(code(r)).toBe('NotFound');
          expect(now()).toEqual(before);
          continue;
        }
        const keys = changed(top.before, top.after);
        const conflict = keys.some((k) => before.get(k) !== top.after.get(k));
        if (conflict) {
          expect(code(r)).toBe('UndoConflict');
          expect(now()).toEqual(before);
          seen.conflicts++;
          continue;
        }
        expect(r.ok, JSON.stringify(r)).toBe(true);
        expect(now()).toEqual(apply(before, top.before, keys));
        seen.undos++;
        expect(undoGuarantees[top.type]).toMatchObject({ refs: true, head: true });
        top.status = 'undone';
        continue;
      }
      if (step.type === 'redo') {
        const before = now();
        const next = model.find((e) => e.status === 'undone');
        const r = await h.runner.redo();
        if (next === undefined) {
          expect(code(r)).toBe('NotFound');
          continue;
        }
        const keys = changed(next.before, next.after);
        const conflict = keys.some((k) => before.get(k) !== next.before.get(k));
        if (conflict) {
          expect(code(r)).toBe('UndoConflict');
          expect(now()).toEqual(before);
          seen.conflicts++;
          continue;
        }
        expect(r.ok, JSON.stringify(r)).toBe(true);
        expect(now()).toEqual(apply(before, next.after, keys));
        seen.redos++;
        next.status = 'done';
        continue;
      }
      const spec = specOf(step);
      if (spec === undefined) continue;
      const before = now();
      const r = await h.runner.run(spec);
      const after = now();
      if (!r.ok) {
        expect(['PreconditionFailed', 'NotFound']).toContain(r.error.code);
        expect(after).toEqual(before);
        seen.refused++;
        continue;
      }
      seen.runs++;
      const journaled = (r.value as { journalEntryId?: string }).journalEntryId !== undefined;
      expect(journaled).toBe(true);
      for (let i = model.length - 1; i >= 0; i--)
        if (model[i]?.status === 'undone') model.splice(i, 1);
      model.push({ type: spec.type, before, after, status: 'done' });
    }
    // The journal agrees with the model.
    expect(h.journal.entries(h.session).map((e) => [e.type, e.status])).toEqual(
      model.map((e) => [e.type, e.status]),
    );
  } finally {
    await h.dispose();
  }
}

describe('undo/redo model', () => {
  it('random command/undo/redo sequences restore observableState per undoGuarantees', async () => {
    await fc.assert(
      fc.asyncProperty(fc.array(arbStep, { minLength: 8, maxLength: 30 }), (steps) => check(steps)),
      { numRuns: Number(process.env['FC_NUM_RUNS'] ?? 100) },
    );
    expect(seen.runs).toBeGreaterThan(100);
    expect(seen.undos).toBeGreaterThan(20);
    expect(seen.redos).toBeGreaterThan(5);
    expect(seen.conflicts).toBeGreaterThan(0);
    expect(seen.refused).toBeGreaterThan(0);
  }, 120_000);

  it('a fixed scenario with conflicts and redo', async () => {
    await check([
      { type: 'commit', message: 'one', files: { 'README.md': 'x\n' } },
      { type: 'branch.create', name: 'feature' },
      { type: 'tag.create', name: 'v1', annotated: false },
      { type: 'undo' },
      { type: 'external', ref: 'refs/tags/v1', to: 'first' },
      { type: 'redo' },
      { type: 'undo' },
      { type: 'external', ref: 'refs/heads/main', to: 'first' },
      { type: 'undo' },
      { type: 'reset', mode: 'hard', steps: 0 },
      { type: 'undo' },
      { type: 'redo' },
      { type: 'stage', files: { 'with space.txt': 'ü\n' } },
      { type: 'undo' },
      { type: 'redo' },
      { type: 'redo' },
    ]);
  });
});
