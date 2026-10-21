/**
 * The undo extension: the pure decision of the next undo step (journal, abort-if-in-progress,
 * abort-then-undo, bisect), and `RewriteUndoService` driving the executor and the journal.
 */
import { describe, expect, it } from 'vitest';

import { err, ok } from '@git-averse/kernel';

import type { CommandExecutor, JournalEntry, UndoJournal } from '../commands/index.js';

import { expectErr, expectOk } from './__fixtures__/checks.js';
import { FakeRepo, brand, fakeError } from './__fixtures__/fake-repo.js';

import { RewriteUndoService, decideRewriteUndo } from './index.js';

function entry(type: string, result: unknown, status: 'done' | 'undone' = 'done'): JournalEntry {
  return {
    id: `op-${type}`,
    at: 1,
    type,
    params: {},
    description: { key: 'k', fallback: type },
    touches: [],
    snapshot: null,
    result,
    after: null,
    status,
  };
}

const stoppedMerge = entry('merge', { status: 'stopped', operation: 'merge' });
const stoppedRebase = entry('rebase', { status: 'stopped', operation: 'rebase' });
const done = entry('commit', {});

describe('decideRewriteUndo', () => {
  it('undoes the journal when nothing is in progress', () => {
    expect(decideRewriteUndo({ kind: 'none' }, undefined)).toEqual({ kind: 'nothing' });
    expect(decideRewriteUndo({ kind: 'none' }, done)).toEqual({ kind: 'undo', entry: done });
    expect(decideRewriteUndo({ kind: 'none' }, stoppedMerge)).toEqual({
      kind: 'undo',
      entry: stoppedMerge,
    });
  });

  it('aborts first, and undoes the entry when it started the operation', () => {
    const merge = { kind: 'merge' as const, heads: [] };
    expect(decideRewriteUndo(merge, stoppedMerge)).toEqual({
      kind: 'abortThenUndo',
      operation: 'merge',
      entry: stoppedMerge,
    });
    expect(decideRewriteUndo(merge, stoppedRebase)).toEqual({ kind: 'abort', operation: 'merge' });
    expect(decideRewriteUndo(merge, done)).toEqual({ kind: 'abort', operation: 'merge' });
    expect(decideRewriteUndo(merge, undefined)).toEqual({ kind: 'abort', operation: 'merge' });
    expect(
      decideRewriteUndo(
        { kind: 'revert', head: brand.oid('a'.repeat(40)) },
        entry('revert', { status: 'stopped', operation: 'revert' }),
      ),
    ).toEqual({ kind: 'abort', operation: 'revert' });
    expect(
      decideRewriteUndo(
        { kind: 'cherryPick', head: brand.oid('a'.repeat(40)) },
        entry('cherryPick', { status: 'stopped', operation: 'cherryPick' }),
      ).kind,
    ).toBe('abortThenUndo');
    expect(
      decideRewriteUndo({ kind: 'rebase', interactive: false }, entry('rebase', null)).kind,
    ).toBe('abort');
    expect(
      decideRewriteUndo(
        { kind: 'rebase', interactive: false },
        entry('rebase', { status: 'completed' }),
      ).kind,
    ).toBe('abort');
  });

  it('is blocked during a bisect', () => {
    expect(decideRewriteUndo({ kind: 'bisect' }, done)).toEqual({
      kind: 'blocked',
      operation: 'bisect',
    });
  });
});

describe('RewriteUndoService', () => {
  function setup(
    o: {
      entries?: JournalEntry[];
      undo?: ReturnType<UndoJournal['undo']>;
      abort?: Awaited<ReturnType<CommandExecutor['run']>>;
    } = {},
  ) {
    const r = new FakeRepo();
    r.commit('a');
    const runs: unknown[] = [];
    const executor = {
      run: (_s: unknown, spec: unknown) => {
        runs.push(spec);
        r.op = { kind: 'none' };
        return Promise.resolve(
          o.abort ??
            ok({
              opId: 'x',
              value: {},
              warnings: [{ code: 'w1', message: { key: 'w', fallback: 'w' } }],
            }),
        );
      },
    } as unknown as CommandExecutor;
    const journalCalls: string[] = [];
    const journal = {
      load: () => Promise.resolve(ok(o.entries ?? [])),
      undo: () => {
        journalCalls.push('undo');
        return (
          o.undo ??
          Promise.resolve(ok({ opId: 'u', value: (o.entries ?? []).at(-1), warnings: [] }))
        );
      },
      redo: () => {
        journalCalls.push('redo');
        return Promise.resolve(ok({ opId: 'r', value: done, warnings: [] }));
      },
    } as unknown as UndoJournal;
    return { r, runs, journalCalls, svc: new RewriteUndoService({ executor, journal }) };
  }

  it('next() reads the operation and the newest done entry', async () => {
    const { r, svc } = setup({ entries: [stoppedMerge, entry('commit', {}, 'undone')] });
    r.op = { kind: 'merge', heads: [] };
    expect(expectOk(await svc.next(r.session()))).toEqual({
      kind: 'abortThenUndo',
      operation: 'merge',
      entry: stoppedMerge,
    });
    r.failNext('discovery.operationState', fakeError('Io'));
    expectErr(await svc.next(r.session()), 'Io');
  });

  it('undo without an operation is the journal undo', async () => {
    const { r, svc, runs, journalCalls } = setup({ entries: [done] });
    const u = expectOk(await svc.undo(r.session()));
    expect(u).toEqual({ entry: done, warnings: [] });
    expect(runs).toEqual([]);
    expect(journalCalls).toEqual(['undo']);
    expectOk(await svc.redo(r.session()));
    expect(journalCalls).toEqual(['undo', 'redo']);
  });

  it('nothing to undo is the journal NotFound', async () => {
    const { r, svc } = setup({
      undo: Promise.resolve(err(fakeError('NotFound'))),
    });
    expectErr(await svc.undo(r.session()), 'NotFound');
  });

  it('aborts an operation started elsewhere, without touching the journal', async () => {
    const { r, svc, runs, journalCalls } = setup({ entries: [done] });
    r.op = { kind: 'rebase', interactive: true };
    const u = expectOk(await svc.undo(r.session()));
    expect(u.aborted).toBe('rebase');
    expect(u.entry).toBeUndefined();
    expect(u.warnings.map((w) => w.code)).toEqual(['w1']);
    expect(runs).toEqual([{ type: 'rewrite.abort', params: { expect: 'rebase' } }]);
    expect(journalCalls).toEqual([]);
  });

  it('aborts and then undoes the entry that started the operation', async () => {
    const { r, svc, journalCalls } = setup({ entries: [stoppedMerge] });
    r.op = { kind: 'merge', heads: [] };
    const u = expectOk(await svc.undo(r.session()));
    expect(u.aborted).toBe('merge');
    expect(u.entry).toBe(stoppedMerge);
    expect(journalCalls).toEqual(['undo']);
  });

  it('keeps the abort and warns when the entry cannot be undone afterwards', async () => {
    const { r, svc } = setup({
      entries: [stoppedMerge],
      undo: Promise.resolve(err(fakeError('UndoConflict'))),
    });
    r.op = { kind: 'merge', heads: [] };
    const u = expectOk(await svc.undo(r.session()));
    expect(u.aborted).toBe('merge');
    expect(u.entry).toBeUndefined();
    expect(u.warnings.map((w) => [w.code, w.details])).toEqual([
      ['w1', undefined],
      ['rewrite.undoAfterAbort', { code: 'UndoConflict' }],
    ]);
  });

  it('returns a failed abort and refuses during a bisect', async () => {
    const failing = setup({ entries: [stoppedMerge], abort: err(fakeError('GitFailed')) });
    failing.r.op = { kind: 'merge', heads: [] };
    expectErr(await failing.svc.undo(failing.r.session()), 'GitFailed');
    const b = setup();
    b.r.op = { kind: 'bisect' };
    expectErr(await b.svc.undo(b.r.session()), 'PreconditionFailed');
    const broken = setup();
    broken.r.failNext('discovery.operationState', fakeError('Io'));
    expectErr(await broken.svc.undo(broken.r.session()), 'Io');
  });
});
