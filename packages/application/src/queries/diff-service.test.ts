import { afterEach, describe, expect, it } from 'vitest';

import type { TestSession } from '@git-averse/application-testing';
import {
  unsafeOid,
  unsafeRepoRelativePath,
  unsafeRevspec,
  type DiffLine,
  type FileDiff,
} from '@git-averse/domain';
import { scenarioBuilder, type ScenarioBuilder } from '@git-averse/testing';

import { changed, sessionOf } from './__fixtures__/harness.js';
import { DiffService, maxIntralineHunkLines, withWords } from './diff-service.js';

const sessions: TestSession[] = [];
afterEach(async () => {
  for (const s of sessions.splice(0)) await s.dispose();
});

function history(): ScenarioBuilder {
  const b = scenarioBuilder({ path: '/repo' });
  b.commit('a', { files: { 'a.txt': 'one two three\nkeep\n', 'b.txt': 'b\n' } });
  b.commit('b', { files: { 'a.txt': 'one 2 three\nkeep\n', 'c.txt': 'c\n' } });
  b.commit('c', { files: { 'b.txt': null, 'bin.dat': new Uint8Array([0, 1, 2, 0]) } });
  b.worktree({ 'a.txt': 'one 2 3\nkeep\n', 'wip.txt': 'w\n' });
  return b;
}

async function open(b = history()) {
  const r = await sessionOf(b.build());
  sessions.push(r.s);
  return { ...r, b };
}

const path = (p: string) => unsafeRepoRelativePath(p);

describe('DiffService.summary', () => {
  it('lists the files of a commit and caches by object id and options', async () => {
    const { s, model, b } = await open();
    const diffs = new DiffService();
    const spec = { kind: 'commit', oid: b.oid('b') } as const;
    const r = await diffs.summary(s, spec, {});
    expect(r.ok && r.value.files.map((f) => [f.path, f.status])).toEqual([
      ['a.txt', 'M'],
      ['c.txt', 'A'],
    ]);
    await diffs.summary(s, spec, {});
    expect(model.callCount('diff.summary')).toBe(1);
    await diffs.summary(s, { ...spec, parent: 'first' }, {});
    expect(model.callCount('diff.summary')).toBe(1);
    await diffs.summary(s, spec, { renames: true });
    expect(model.callCount('diff.summary')).toBe(2);
    // Commit diffs survive any change: object ids are immutable.
    changed(s, ['refs', 'head', 'index', 'worktree']);
    await diffs.summary(s, spec, {});
    expect(model.callCount('diff.summary')).toBe(2);
  });

  it('worktree diffs are cached until the worktree, index or HEAD moves', async () => {
    const { s, model } = await open();
    const diffs = new DiffService();
    const r = await diffs.summary(s, { kind: 'worktree' }, {});
    expect(r.ok && r.value.files.map((f) => f.path)).toContain('a.txt');
    await diffs.summary(s, { kind: 'worktree' }, {});
    expect(model.callCount('diff.summary')).toBe(1);
    changed(s, ['refs']);
    await diffs.summary(s, { kind: 'worktree' }, {});
    expect(model.callCount('diff.summary')).toBe(1);
    changed(s, ['worktree']);
    await diffs.summary(s, { kind: 'worktree' }, {});
    expect(model.callCount('diff.summary')).toBe(2);
    await diffs.summary(s, { kind: 'index' }, {});
    await diffs.summary(s, { kind: 'head' }, {});
    await diffs
      .summary(s, { kind: 'commitVsWorktree', oid: unsafeOid('a'.repeat(40)) }, {})
      .catch(() => undefined);
    expect(model.callCount('diff.summary')).toBe(5);
  });

  it('a live read racing with a worktree change is not stored', async () => {
    const { s, model } = await open();
    const original = model.diff.summary.bind(model.diff);
    let first = true;
    (model.diff as { summary: typeof original }).summary = async (repo, spec, opts, o) => {
      if (first) {
        first = false;
        s.generations.bump(['worktree']);
      }
      return original(repo, spec, opts, o);
    };
    const diffs = new DiffService();
    await diffs.summary(s, { kind: 'worktree' }, {});
    await diffs.summary(s, { kind: 'worktree' }, {});
    expect(model.callCount('diff.summary')).toBe(2);
  });

  it('resolves a range to object ids first (cached by ids); stash diffs are not cached', async () => {
    const { s, model, b } = await open(history().stash({ files: { 'a.txt': 'stash\n' } }));
    const diffs = new DiffService();
    const range = {
      kind: 'range',
      from: unsafeRevspec('HEAD~2'),
      to: unsafeRevspec('HEAD'),
    } as const;
    const r = await diffs.summary(s, range, {});
    expect(r.ok && r.value.files.map((f) => f.path)).toEqual([
      'a.txt',
      'b.txt',
      'bin.dat',
      'c.txt',
    ]);
    const call = s.recorded.calls.filter((c) => c.method === 'summary').at(-1);
    expect(call?.args[1]).toEqual({ kind: 'range', from: b.oid('a'), to: b.oid('c') });
    await diffs.summary(
      s,
      { kind: 'range', from: unsafeRevspec(b.oid('a')), to: unsafeRevspec('main') },
      {},
    );
    expect(model.callCount('diff.summary')).toBe(1);
    expect(model.callCount('log.revParse')).toBe(4);
    await diffs.summary(s, { kind: 'stash', index: 0 }, {});
    await diffs.summary(s, { kind: 'stash', index: 0 }, {});
    expect(model.callCount('diff.summary')).toBe(3);
  });

  it('propagates unknown revisions and engine errors', async () => {
    const { s, model } = await open();
    const diffs = new DiffService();
    expect(
      await diffs.summary(
        s,
        { kind: 'range', from: unsafeRevspec('nope'), to: unsafeRevspec('HEAD') },
        {},
      ),
    ).toMatchObject({ ok: false, error: { code: 'UnknownRevision' } });
    expect(
      await diffs.summary(s, { kind: 'commit', oid: unsafeOid('d'.repeat(40)) }, {}),
    ).toMatchObject({ ok: false, error: { code: 'UnknownRevision' } });
    model.failNext('diff.summary', 'GitFailed');
    expect(await diffs.summary(s, { kind: 'index' }, {})).toMatchObject({
      ok: false,
      error: { code: 'GitFailed' },
    });
    const c = new AbortController();
    c.abort();
    expect(await diffs.summary(s, { kind: 'index' }, {}, { signal: c.signal })).toMatchObject({
      ok: false,
      error: { code: 'Cancelled' },
    });
  });
});

describe('DiffService.file', () => {
  it('returns hunks with intraline word pairs, cached', async () => {
    const { s, model, b } = await open();
    const diffs = new DiffService();
    const spec = { kind: 'commit', oid: b.oid('b') } as const;
    const r = await diffs.file(s, spec, path('a.txt'), {});
    if (!r.ok) throw new Error(r.error.code);
    const lines = r.value.hunks.flatMap((h) => h.lines);
    expect(lines.map((l) => l.kind)).toEqual(['del', 'add', 'context']);
    expect(r.value.words).toHaveLength(1);
    const pair = r.value.words?.[0];
    expect(pair).toMatchObject({ delIndex: 0, addIndex: 1 });
    expect(pair?.segments.map((x) => [x.kind, x.text])).toContainEqual(['add', '2']);
    await diffs.file(s, spec, path('a.txt'), {});
    expect(model.callCount('diff.file')).toBe(1);
    const plain = await diffs.file(s, spec, path('a.txt'), { intraline: false });
    expect(plain.ok && plain.value.words).toBeUndefined();
    expect(model.callCount('diff.file')).toBe(2);
  });

  it('binary files get no words; a missing path is NotFound', async () => {
    const { s, b } = await open();
    const diffs = new DiffService();
    const bin = await diffs.file(s, { kind: 'commit', oid: b.oid('c') }, path('bin.dat'), {});
    expect(bin.ok && bin.value.binary).toBe(true);
    expect(bin.ok && bin.value.words).toBeUndefined();
    expect(await diffs.file(s, { kind: 'commit', oid: b.oid('c') }, path('zzz'), {})).toMatchObject(
      {
        ok: false,
        error: { code: 'NotFound' },
      },
    );
  });

  it('worktree file diffs are live', async () => {
    const { s, model } = await open();
    const diffs = new DiffService();
    const r = await diffs.file(s, { kind: 'worktree' }, path('a.txt'), {});
    expect(r.ok && r.value.words?.length).toBe(1);
    await diffs.file(s, { kind: 'worktree' }, path('a.txt'), {});
    expect(model.callCount('diff.file')).toBe(1);
    changed(s, ['index']);
    await diffs.file(s, { kind: 'worktree' }, path('a.txt'), {});
    expect(model.callCount('diff.file')).toBe(2);
    model.failNext('diff.file', 'GitFailed');
    changed(s, ['index']);
    expect(await diffs.file(s, { kind: 'worktree' }, path('a.txt'), {})).toMatchObject({
      ok: false,
      error: { code: 'GitFailed' },
    });
    expect(
      await diffs.file(
        s,
        { kind: 'range', from: unsafeRevspec('x y'), to: unsafeRevspec('HEAD') },
        path('a.txt'),
        {},
      ),
    ).toMatchObject({ ok: false });
  });
});

describe('withWords', () => {
  const line = (kind: DiffLine['kind'], text: string): DiffLine => ({ kind, text });
  const base: FileDiff = {
    path: path('x'),
    status: 'M',
    binary: false,
    eol: 'lf',
    truncated: false,
    noNewlineAtEof: { old: false, new: false },
    hunks: [],
  };
  const header = { oldStart: 1, oldLines: 1, newStart: 1, newLines: 1 };

  it('indexes pairs into the concatenated lines of every hunk; never across hunks', () => {
    const d = withWords({
      ...base,
      hunks: [
        { header, lines: [line('context', 'c'), line('del', 'a b'), line('add', 'a c')] },
        { header, lines: [line('del', 'x'), line('context', 'k'), line('add', 'y')] },
        { header, lines: [line('del', 'p q'), line('del', 'r'), line('add', 'p z')] },
      ],
    });
    expect(d.words?.map((w) => [w.delIndex, w.addIndex])).toEqual([
      [1, 2],
      [6, 8],
    ]);
  });

  it('skips huge hunks and binary diffs; an empty diff has no pairs', () => {
    const big = Array.from({ length: maxIntralineHunkLines / 2 + 1 }, (_, i) => [
      line('del', `a${String(i)}`),
      line('add', `b${String(i)}`),
    ]).flat();
    expect(withWords({ ...base, hunks: [{ header, lines: big }] }).words).toEqual([]);
    expect(withWords({ ...base, binary: true }).words).toBeUndefined();
    expect(withWords(base).words).toEqual([]);
  });
});

describe('DiffService.combinedSummary', () => {
  it('unions the commits and optionally the WIP changes, sorted by path', async () => {
    const { s, b } = await open();
    const diffs = new DiffService();
    const r = await diffs.combinedSummary(s, [b.oid('c'), b.oid('b'), b.oid('c')], {
      includeWip: false,
    });
    expect(r.ok && r.value.files.map((f) => [f.path, f.status])).toEqual([
      ['a.txt', 'M'],
      ['b.txt', 'D'],
      ['bin.dat', 'A'],
      ['c.txt', 'A'],
    ]);
    const wip = await diffs.combinedSummary(s, [b.oid('c')], { includeWip: true });
    // The commit's entry wins for a path changed in both; WIP-only paths are added.
    expect(wip.ok && wip.value.files.map((f) => [f.path, f.status])).toEqual([
      ['a.txt', 'M'],
      ['b.txt', 'D'],
      ['bin.dat', 'A'],
      ['wip.txt', 'A'],
    ]);
    const onlyWip = await diffs.combinedSummary(s, [], { includeWip: true });
    expect(onlyWip.ok && onlyWip.value.files.map((f) => f.path)).toEqual(['a.txt', 'wip.txt']);
    expect(await diffs.combinedSummary(s, [], { includeWip: false })).toMatchObject({
      ok: false,
      error: { code: 'InvalidArgument' },
    });
  });

  it('propagates errors of either side; a bare repository ignores includeWip', async () => {
    const { s, model, b } = await open();
    const diffs = new DiffService();
    model.failNext('diff.combinedSummary', 'GitFailed');
    expect(await diffs.combinedSummary(s, [b.oid('b')], { includeWip: true })).toMatchObject({
      ok: false,
      error: { code: 'GitFailed' },
    });
    changed(s, ['worktree']);
    model.failNext('diff.summary', 'IndexLocked');
    expect(await diffs.combinedSummary(s, [b.oid('b')], { includeWip: true })).toMatchObject({
      ok: false,
      error: { code: 'IndexLocked' },
    });
    const bare = await sessionOf(
      scenarioBuilder({ path: '/r.git', bare: true })
        .commit('a', { files: { x: 'x\n' } })
        .build(),
    );
    sessions.push(bare.s);
    const oid = bare.model.data.commits[0]?.oid;
    if (oid === undefined) throw new Error('fixture');
    const r = await diffs.combinedSummary(bare.s, [oid], { includeWip: true });
    expect(r.ok && r.value.files.map((f) => f.path)).toEqual(['x']);
  });
});
