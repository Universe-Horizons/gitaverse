import { describe, expect, it } from 'vitest';

import { AppError, err, ok } from '@git-averse/kernel';

import { documentVersion, migrateDocument, migrations, type Migration } from './migrations.js';
import { appStateSchemas, appStateKeys } from './model.js';

describe('documentVersion', () => {
  it('is 0 without schemaVersion, the number when valid, undefined when malformed', () => {
    expect(documentVersion([])).toBe(0);
    expect(documentVersion({})).toBe(0);
    expect(documentVersion(null)).toBe(0);
    expect(documentVersion({ schemaVersion: 3 })).toBe(3);
    expect(documentVersion({ schemaVersion: '1' })).toBeUndefined();
    expect(documentVersion({ schemaVersion: -1 })).toBeUndefined();
    expect(documentVersion({ schemaVersion: 1.5 })).toBeUndefined();
  });
});

describe('migrations v0 -> v1 (fixture documents)', () => {
  it('recents: bare strings and objects with legacy fields', () => {
    const r = migrateDocument('recents', [
      '/a/b',
      { path: '/c', lastOpened: 123, alias: 'See' },
      { repoPath: '/d' },
      42,
      { nopath: true },
      '',
    ]);
    expect(r.ok).toBe(true);
    if (!r.ok) return;
    expect(r.value.fromVersion).toBe(0);
    expect(r.value.migrated).toBe(true);
    expect(appStateSchemas.recents.parse(r.value.doc).items).toEqual([
      { path: '/a/b', lastOpenedAt: 0, missing: false },
      { path: '/c', alias: 'See', lastOpenedAt: 123, missing: false },
      { path: '/d', lastOpenedAt: 0, missing: false },
    ]);
  });
  it('favourites: strings and objects', () => {
    const r = migrateDocument('favourites', ['/x', { path: '/y' }, null]);
    expect(r.ok && appStateSchemas.favourites.parse(r.value.doc).items).toEqual([
      { path: '/x', addedAt: 0 },
      { path: '/y', addedAt: 0 },
    ]);
  });
  it('tabs: order follows the position of valid entries', () => {
    const r = migrateDocument('tabs', ['/a', { path: '/b', group: 'g', name: 'B' }, 7, '/c']);
    expect(r.ok && appStateSchemas.tabs.parse(r.value.doc).items).toEqual([
      { repoPath: '/a', order: 0 },
      { repoPath: '/b', alias: 'B', worktreeGroup: 'g', order: 1 },
      { repoPath: '/c', order: 3 },
    ]);
  });
  it('repoUi: legacy columns, hidden, solo and commitLimit', () => {
    const r = migrateDocument('repoUi', {
      '/repo one': {
        columns: ['graph', 'message', 'date'],
        hidden: ['a', 7, ''],
        solo: ['b'],
        commitLimit: 800,
      },
      '/repo two': {},
      '/bad': 'x',
      '': { columns: [] },
    });
    expect(r.ok).toBe(true);
    if (!r.ok) return;
    const doc = appStateSchemas.repoUi.parse(r.value.doc);
    expect(doc.repos.map((e) => e.key)).toEqual(['/repo one', '/repo two']);
    const one = doc.repos[0]?.state;
    expect(one?.graphColumns.filter((c) => c.visible).map((c) => c.id)).toEqual([
      'graph',
      'message',
      'date',
    ]);
    expect(one?.hiddenRefs).toEqual(['a']);
    expect(one?.soloedRefs).toEqual(['b']);
    expect(one?.initialCommitLimit).toBe(800);
    expect(doc.repos[1]?.state.initialCommitLimit).toBe(2000);
  });
  it.each([-5, 100, 2.5, 2_000_000, '800', undefined])(
    'repoUi: a legacy commitLimit of %s falls back to the default',
    (commitLimit) => {
      const r = migrateDocument('repoUi', { '/r': { commitLimit } });
      expect(
        r.ok && appStateSchemas.repoUi.parse(r.value.doc).repos[0]?.state.initialCommitLimit,
      ).toBe(2000);
    },
  );
  it.each(appStateKeys)('%s: a non-container v0 document is a ParseError', (key) => {
    const bad = key === 'repoUi' ? [] : { not: 'a list' };
    const r = migrateDocument(key, bad);
    expect(!r.ok && r.error.code).toBe('ParseError');
  });
  it('is a no-op for a current document', () => {
    const doc = { schemaVersion: 1, items: [] };
    const r = migrateDocument('tabs', doc);
    expect(r).toEqual({ ok: true, value: { doc, fromVersion: 1, migrated: false } });
  });
  it('reports Unsupported for a document from a newer build', () => {
    const r = migrateDocument('tabs', { schemaVersion: 2, items: [] });
    expect(!r.ok && r.error.code).toBe('Unsupported');
  });
  it('reports ParseError for a malformed schemaVersion', () => {
    const r = migrateDocument('tabs', { schemaVersion: 'one' });
    expect(!r.ok && r.error.code).toBe('ParseError');
  });
  it('has exactly one 0->1 step per key', () => {
    for (const key of appStateKeys) {
      expect(migrations.filter((m) => m.key === key).map((m) => [m.from, m.to])).toEqual([[0, 1]]);
    }
  });
});

describe('migration chain mechanics (synthetic chain)', () => {
  const step = (from: number, tag: string): Migration => ({
    key: 'tabs',
    from,
    to: from + 1,
    migrate: (d) => ok({ ...(d as object), [tag]: true }),
  });
  it('applies steps in order v0 -> vN', () => {
    const chain = [step(2, 'c'), step(0, 'a'), step(1, 'b')];
    const r = migrateDocument('tabs', { schemaVersion: 0 }, chain, 3);
    expect(r.ok && r.value.doc).toEqual({ schemaVersion: 0, a: true, b: true, c: true });
    const partial = migrateDocument('tabs', { schemaVersion: 2 }, chain, 3);
    expect(partial.ok && partial.value.doc).toEqual({ schemaVersion: 2, c: true });
  });
  it('fails with ParseError when a step is missing', () => {
    const r = migrateDocument('tabs', {}, [step(0, 'a'), step(2, 'c')], 3);
    expect(!r.ok && r.error.code).toBe('ParseError');
  });
  it('only uses steps of the same key', () => {
    const other: Migration = { ...step(0, 'x'), key: 'recents' };
    const r = migrateDocument('tabs', {}, [other], 1);
    expect(!r.ok && r.error.code).toBe('ParseError');
  });
  it('stops at the first failing step', () => {
    const failing: Migration = {
      key: 'tabs',
      from: 0,
      to: 1,
      migrate: () =>
        err(AppError.create({ code: 'ParseError', message: { key: 'k', fallback: 'f' } })),
    };
    let reached = false;
    const after: Migration = { ...step(1, 'b'), migrate: () => ((reached = true), ok({})) };
    const r = migrateDocument('tabs', {}, [failing, after], 2);
    expect(r.ok).toBe(false);
    expect(reached).toBe(false);
  });
});
