import { describe, expect, it } from 'vitest';

import { journalFixtures, parseJournalLines } from '@git-averse/application-testing';

import {
  journalMigrations,
  journalSchemaVersion,
  parseJournal,
  replayJournal,
  toMessage,
  toRecordedState,
  type JournalLine,
} from './journal-schema.js';

const J = (o: object): string => JSON.stringify(o);
const header = J({ v: 2, kind: 'header', repo: 'r', worktree: '/w' });
const after = {
  head: { kind: 'branch', ref: 'refs/heads/main', oid: 'a'.repeat(40) },
  refs: { 'refs/heads/main': 'a'.repeat(40) },
};
const entry = (id: string, extra: object = {}): string =>
  J({
    v: 2,
    kind: 'entry',
    id,
    at: 1,
    type: 'commit',
    params: { message: id },
    description: { key: 'k', fallback: id },
    touches: ['refs'],
    snapshot: `s-${id}`,
    result: null,
    after,
    ...extra,
  });
const marker = (kind: 'undone' | 'redone', id: string, extra: object = {}): string =>
  J({ v: 2, kind, id, at: 2, ...extra });

function replay(lines: readonly string[]) {
  const parsed = parseJournal(lines);
  if (!parsed.ok) throw new Error(parsed.error.message.fallback);
  return replayJournal(parsed.value.lines);
}

describe('journal schema migrations', () => {
  it('reads every application-testing fixture (schema 1) through the migrations', () => {
    expect(journalSchemaVersion).toBe(2);
    for (const [name, lines] of Object.entries(journalFixtures)) {
      const v1 = parseJournalLines(lines);
      expect(v1.ok, name).toBe(true);
      const parsed = parseJournal(lines);
      expect(parsed.ok, name).toBe(true);
      if (!parsed.ok || !v1.ok) continue;
      const fixtureEntries = v1.value.filter((l) => l.kind === 'entry').length;
      expect(parsed.value.lines.filter((l) => l.kind === 'entry')).toHaveLength(fixtureEntries);
      expect(parsed.value.migrated).toBe(true);
      for (const l of parsed.value.lines) {
        expect(l.v).toBe(2);
        if (l.kind === 'entry') expect(l.after).toBeNull();
      }
    }
  });

  it('replays the fixtures into the expected undo stacks', () => {
    expect(replay(journalFixtures['empty'] ?? []).entries).toEqual([]);
    const single = replay(journalFixtures['single'] ?? []);
    expect(single.header).toEqual({ repo: 'fixture-repo', worktree: 'main' });
    expect(single.entries.map((e) => [e.id, e.status, e.after])).toEqual([['op-1', 'done', null]]);
    const ur = replay(journalFixtures['undo-redo'] ?? []);
    expect(ur.entries.map((e) => [e.id, e.type, e.status])).toEqual([
      ['op-1', 'commit', 'done'],
      ['op-2', 'branch.create', 'done'],
    ]);
    const uni = replay(journalFixtures['unicode-and-spaces'] ?? []);
    expect(uni.header?.worktree).toBe('wt with space');
    expect(uni.entries[0]?.params).toEqual({ message: 'Änderung \u{1F600} "quoted"\nsecond line' });
    const torn = parseJournal(journalFixtures['torn-last-line'] ?? []);
    expect(torn.ok && torn.value.dropped).toEqual([{ line: 3, reason: 'json' }]);
    expect(replay(journalFixtures['torn-last-line'] ?? []).entries.map((e) => e.id)).toEqual([
      'op-1',
    ]);
  });

  it('migrates header and marker lines too', () => {
    const step = journalMigrations[1];
    expect(step?.({ v: 1, kind: 'header', repo: 'r', worktree: 'w' })).toEqual({
      v: 2,
      kind: 'header',
      repo: 'r',
      worktree: 'w',
    });
    expect(step?.({ v: 1, kind: 'entry', id: 'x' })).toEqual({
      v: 2,
      kind: 'entry',
      id: 'x',
      after: null,
    });
  });
});

describe('parseJournal', () => {
  it('refuses a journal written by a newer schema', () => {
    const r = parseJournal([header, J({ v: 3, kind: 'entry' })]);
    expect(r.ok ? undefined : r.error).toMatchObject({
      code: 'ParseError',
      details: { version: 3 },
    });
  });

  it('drops corrupt lines (JSON, shape, unknown kinds, old unknown versions) and blank ones', () => {
    const r = parseJournal([
      header,
      '',
      '   ',
      '{oops',
      J([1, 2]),
      J({ v: 'two' }),
      J({ v: 2.5, kind: 'entry' }),
      J({ v: 2, kind: 'mystery' }),
      J({ v: 0, kind: 'header', repo: 'r', worktree: 'w' }),
      entry('ok'),
      J({
        v: 2,
        kind: 'entry',
        id: 'bad-area',
        at: 1,
        type: 't',
        description: { key: 'k', fallback: 'f' },
        touches: ['nope'],
        snapshot: null,
        after: null,
      }),
    ]);
    expect(r.ok).toBe(true);
    if (!r.ok) return;
    expect(r.value.lines.map((l) => l.kind)).toEqual(['header', 'entry']);
    expect(r.value.dropped).toEqual([
      { line: 4, reason: 'json' },
      { line: 5, reason: 'schema' },
      { line: 6, reason: 'schema' },
      { line: 7, reason: 'schema' },
      { line: 8, reason: 'schema' },
      { line: 9, reason: 'schema' },
      { line: 11, reason: 'schema' },
    ]);
    expect(r.value.migrated).toBe(false);
  });
});

describe('replayJournal', () => {
  it('is a stack: undo marks the newest done entry, redo the oldest undone one', () => {
    const r = replay([
      header,
      entry('a'),
      entry('b'),
      entry('c'),
      marker('undone', 'c'),
      marker('undone', 'b'),
      marker('redone', 'b'),
    ]);
    expect(r.entries.map((e) => [e.id, e.status])).toEqual([
      ['a', 'done'],
      ['b', 'done'],
      ['c', 'undone'],
    ]);
  });

  it('drops the redo branch when a new entry is appended', () => {
    const r = replay([header, entry('a'), entry('b'), marker('undone', 'b'), entry('c')]);
    expect(r.entries.map((e) => [e.id, e.status])).toEqual([
      ['a', 'done'],
      ['c', 'done'],
    ]);
  });

  it('ignores markers that do not fit and keeps the first header', () => {
    const r = replay([
      header,
      J({ v: 2, kind: 'header', repo: 'other', worktree: '/x' }),
      entry('a'),
      entry('b'),
      marker('undone', 'a'),
      marker('redone', 'b'),
      marker('undone', 'zzz'),
      marker('undone', 'b'),
      marker('redone', 'a'),
    ]);
    expect(r.header).toEqual({ repo: 'r', worktree: '/w' });
    expect(r.entries.map((e) => [e.id, e.status])).toEqual([
      ['a', 'done'],
      ['b', 'undone'],
    ]);
  });

  it('applies the new state and snapshot of a re-executed redo', () => {
    const newAfter = {
      head: { kind: 'detached', oid: 'b'.repeat(40) },
      refs: {},
      indexTree: 'c'.repeat(40),
    };
    const r = replay([
      header,
      entry('a', { snapshotCommit: 'd'.repeat(40) }),
      marker('undone', 'a'),
      marker('redone', 'a', { after: newAfter, snapshot: 's2', snapshotCommit: 'e'.repeat(40) }),
    ]);
    expect(r.entries[0]).toMatchObject({
      status: 'done',
      after: newAfter,
      snapshot: 's2',
      snapshotCommit: 'e'.repeat(40),
    });
    const plain = replay([header, entry('a'), marker('undone', 'a'), marker('redone', 'a')]);
    expect(plain.entries[0]?.after).toEqual(after);
    expect(plain.entries[0]?.snapshotCommit).toBeUndefined();
  });

  it('works without a header', () => {
    const lines: JournalLine[] = [];
    expect(replayJournal(lines)).toEqual({ header: undefined, entries: [] });
  });
});

describe('record converters', () => {
  it('drop undefined optionals', () => {
    expect(toMessage({ key: 'k', fallback: 'f' })).toEqual({ key: 'k', fallback: 'f' });
    expect(toMessage({ key: 'k', fallback: 'f', params: { n: 1 } })).toEqual({
      key: 'k',
      fallback: 'f',
      params: { n: 1 },
    });
    expect(toRecordedState({ head: { kind: 'unborn' }, refs: { a: null } })).toEqual({
      head: { kind: 'unborn' },
      refs: { a: null },
    });
    expect(
      toRecordedState({ head: { kind: 'detached', oid: 'x' }, refs: {}, indexTree: 't' }),
    ).toEqual({
      head: { kind: 'detached', oid: 'x' },
      refs: {},
      indexTree: 't',
    });
  });
});
