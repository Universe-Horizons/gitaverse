import { describe, expect, it } from 'vitest';

import { InMemoryDocumentStore } from '@git-averse/testing';

import { harness, settle } from './__fixtures__/harness.js';
import {
  DEFAULT_INITIAL_COMMIT_LIMIT,
  documentNames,
  RECENTS_CAP,
  TABS_CAP,
  FAVOURITES_CAP,
  REPO_UI_CAP,
} from './model.js';
import type { AppStateKey, OpenTab } from './model.js';
import { type AppStateService } from './service.js';

function track(service: AppStateService): (readonly AppStateKey[])[] {
  const seen: (readonly AppStateKey[])[] = [];
  service.events.on('appstate.changed', (e) => seen.push(e.keys));
  return seen;
}

const tab = (repoPath: string, order: number, extra: Partial<OpenTab> = {}): OpenTab => ({
  repoPath,
  order,
  ...extra,
});

describe('load', () => {
  it('starts with defaults when nothing is stored and emits nothing', async () => {
    const { service } = harness();
    const seen = track(service);
    expect((await service.load()).ok).toBe(true);
    expect(service.recents.list()).toEqual([]);
    expect(service.favourites.list()).toEqual([]);
    expect(service.tabs.list()).toEqual([]);
    expect(service.repoUi.get('x').initialCommitLimit).toBe(2000);
    expect(seen).toEqual([]);
  });

  it('is cancellable before reading', async () => {
    const { service, store } = harness();
    const c = new AbortController();
    c.abort();
    const r = await service.load({ signal: c.signal });
    expect(!r.ok && r.error.code).toBe('Cancelled');
    expect(store.writes).toEqual([]);
  });

  it('is cancellable between documents', async () => {
    const { service, store } = harness();
    const c = new AbortController();
    const original = store.read.bind(store);
    store.read = async (name, o) => {
      const r = await original(name, o);
      c.abort();
      return r;
    };
    const r = await service.load({ signal: c.signal });
    expect(!r.ok && r.error.code).toBe('Cancelled');
  });

  it('propagates Io errors', async () => {
    const { service, store } = harness();
    store.failNext('read', 'Io');
    const r = await service.load();
    expect(!r.ok && r.error.code).toBe('Io');
  });

  it('restores state written by a previous service and emits for loaded keys', async () => {
    const a = harness();
    await a.service.recents.touch('/repo/a');
    await a.service.favourites.add('/repo/a');
    const b = harness(a.store, a.clock);
    const seen = track(b.service);
    expect((await b.service.load()).ok).toBe(true);
    expect(b.service.recents.list().map((r) => r.path)).toEqual(['/repo/a']);
    expect(b.service.favourites.list().map((r) => r.path)).toEqual(['/repo/a']);
    expect(seen).toEqual([['recents', 'favourites']]);
    b.service.dispose();
    a.service.dispose();
  });

  it('loading twice does not re-emit when nothing changed', async () => {
    const a = harness();
    await a.service.recents.touch('/r');
    const b = harness(a.store, a.clock);
    await b.service.load();
    const seen = track(b.service);
    await b.service.load();
    expect(seen).toEqual([]);
  });
});

describe('recents', () => {
  it('orders most recent first and moves a touched repo to the front', async () => {
    const { service, clock } = harness();
    await service.recents.touch('/a');
    await clock.advance(10);
    await service.recents.touch('/b');
    await clock.advance(10);
    await service.recents.touch('/a');
    expect(service.recents.list().map((r) => r.path)).toEqual(['/a', '/b']);
    expect(service.recents.list()[0]?.lastOpenedAt).toBe(clock.now());
  });

  it('caps the list at RECENTS_CAP, dropping the oldest', async () => {
    const { service } = harness();
    for (let i = 0; i < RECENTS_CAP + 5; i++) await service.recents.touch(`/repo/${String(i)}`);
    const list = service.recents.list();
    expect(list).toHaveLength(RECENTS_CAP);
    expect(list[0]?.path).toBe(`/repo/${String(RECENTS_CAP + 4)}`);
    expect(list.at(-1)?.path).toBe('/repo/5');
  });

  it('keeps the alias unless a new one is given; empty string clears it', async () => {
    const { service } = harness();
    await service.recents.touch('/a', 'Alpha');
    await service.recents.touch('/a');
    expect(service.recents.list()[0]?.alias).toBe('Alpha');
    await service.recents.touch('/a', 'Beta');
    expect(service.recents.list()[0]?.alias).toBe('Beta');
    await service.recents.touch('/a', '');
    expect(service.recents.list()[0]).not.toHaveProperty('alias');
  });

  it('treats trailing separators and Windows case differences as the same repository', async () => {
    const { service } = harness();
    await service.recents.touch('/home/me/repo/');
    await service.recents.touch('/home/me/repo');
    await service.recents.touch('C:\\Work\\Repo');
    await service.recents.touch('c:/work/repo/');
    expect(service.recents.list().map((r) => r.path)).toEqual(['c:/work/repo', '/home/me/repo']);
  });

  it('supports paths with spaces and unicode', async () => {
    const { service } = harness();
    await service.recents.touch('/tmp/my repo/日本語 ✓');
    expect(service.recents.list()[0]?.path).toBe('/tmp/my repo/日本語 ✓');
  });

  it('rejects an empty or blank path without writing', async () => {
    const { service, store } = harness();
    for (const p of ['', '   ']) {
      const r = await service.recents.touch(p);
      expect(!r.ok && r.error.code).toBe('InvalidArgument');
    }
    expect(store.writes).toEqual([]);
  });

  it('rejects an invalid alias (empty after touch is clear, too long is invalid)', async () => {
    const { service } = harness();
    const r = await service.recents.touch('/a', 'x'.repeat(300));
    expect(!r.ok && r.error.code).toBe('InvalidArgument');
    expect(service.recents.list()).toEqual([]);
  });

  it('markMissing flags a repository and touch clears the flag', async () => {
    const { service } = harness();
    await service.recents.touch('/a');
    await service.recents.markMissing('/a/');
    expect(service.recents.list()[0]?.missing).toBe(true);
    await service.recents.touch('/a');
    expect(service.recents.list()[0]?.missing).toBe(false);
  });

  it('markMissing and remove of an unknown path succeed without writing', async () => {
    const { service, store } = harness();
    expect((await service.recents.markMissing('/nope')).ok).toBe(true);
    expect((await service.recents.remove('/nope')).ok).toBe(true);
    expect(store.writes).toEqual([]);
  });

  it('remove deletes the entry', async () => {
    const { service } = harness();
    await service.recents.touch('/a');
    await service.recents.touch('/b');
    await service.recents.remove('/a');
    expect(service.recents.list().map((r) => r.path)).toEqual(['/b']);
  });
});

describe('favourites', () => {
  it('adds in order, ignores duplicates and removes', async () => {
    const { service, store } = harness();
    await service.favourites.add('/a');
    await service.favourites.add('/b');
    const writes = store.writes.length;
    await service.favourites.add('/a/');
    expect(store.writes).toHaveLength(writes);
    expect(service.favourites.list().map((f) => f.path)).toEqual(['/a', '/b']);
    await service.favourites.remove('/a');
    expect(service.favourites.list().map((f) => f.path)).toEqual(['/b']);
  });

  it('rejects an empty path and enforces the cap', async () => {
    const { service } = harness();
    const bad = await service.favourites.add('');
    expect(!bad.ok && bad.error.code).toBe('InvalidArgument');
    const many = Array.from({ length: FAVOURITES_CAP }, (_, i) => ({
      path: `/f/${String(i)}`,
      addedAt: 1,
    }));
    const { service: s2, store } = harness();
    store.simulateExternalChange(documentNames.favourites, { schemaVersion: 1, items: many });
    await s2.load();
    const r = await s2.favourites.add('/one-too-many');
    expect(!r.ok && r.error.code).toBe('InvalidArgument');
  });
});

describe('tabs', () => {
  it('stores tabs sorted by order and renumbered', async () => {
    const { service } = harness();
    await service.tabs.set([tab('/c', 9), tab('/a', 2, { alias: 'A' }), tab('/b', 2)]);
    expect(service.tabs.list()).toEqual([
      { repoPath: '/a', alias: 'A', order: 0 },
      { repoPath: '/b', order: 1 },
      { repoPath: '/c', order: 2 },
    ]);
  });

  it('keeps worktree groups', async () => {
    const { service } = harness();
    await service.tabs.set([
      tab('/main', 0, { worktreeGroup: '/main' }),
      tab('/main-wt', 1, { worktreeGroup: '/main' }),
    ]);
    expect(service.tabs.list().map((t) => t.worktreeGroup)).toEqual(['/main', '/main']);
  });

  it('rejects duplicates (also across spellings), empty paths and too many tabs', async () => {
    const { service, store } = harness();
    const dup = await service.tabs.set([tab('/a', 0), tab('/a/', 1)]);
    expect(!dup.ok && dup.error.code).toBe('InvalidArgument');
    const win = await service.tabs.set([tab('C:\\A', 0), tab('c:/a', 1)]);
    expect(!win.ok && win.error.code).toBe('InvalidArgument');
    const empty = await service.tabs.set([tab('', 0)]);
    expect(!empty.ok && empty.error.code).toBe('InvalidArgument');
    const many = await service.tabs.set(
      Array.from({ length: TABS_CAP + 1 }, (_, i) => tab(`/t${String(i)}`, i)),
    );
    expect(!many.ok && many.error.code).toBe('InvalidArgument');
    expect(store.writes).toEqual([]);
  });

  it('keeps the in-memory tabs identical to what a reload yields (no undefined keys)', async () => {
    const a = harness();
    const loose = { repoPath: '/a', alias: undefined, worktreeGroup: undefined, order: 0 };
    await a.service.tabs.set([loose, { repoPath: '/b', alias: 'B', order: 1 }]);
    expect(a.service.tabs.list()[0]).not.toHaveProperty('alias');
    expect(a.service.tabs.list()[0]).not.toHaveProperty('worktreeGroup');
    const b = harness(a.store, a.clock);
    await b.service.load();
    expect(b.service.tabs.list()).toStrictEqual(a.service.tabs.list());
  });

  it('can clear all tabs and set the same tabs twice without a second write', async () => {
    const { service, store } = harness();
    await service.tabs.set([tab('/a', 0)]);
    const n = store.writes.length;
    await service.tabs.set([tab('/a', 5)]);
    expect(store.writes).toHaveLength(n);
    await service.tabs.set([]);
    expect(service.tabs.list()).toEqual([]);
  });
});

describe('repoUi', () => {
  it('returns defaults for an unknown repository', () => {
    const { service } = harness();
    const s = service.repoUi.get('/unknown');
    expect(s.hiddenRefs).toEqual([]);
    expect(s.filters).toEqual({ hidden: [], soloed: [] });
    expect(s.graphColumns.filter((c) => c.visible)).toHaveLength(3);
  });

  it('merges patches and keeps other repositories separate', async () => {
    const { service } = harness();
    await service.repoUi.update('/r1', { hiddenRefs: ['refs/heads/x'] });
    await service.repoUi.update('/r1', { initialCommitLimit: 800 });
    await service.repoUi.update('/r2', { soloedRefs: ['refs/heads/y'] });
    expect(service.repoUi.get('/r1')).toMatchObject({
      hiddenRefs: ['refs/heads/x'],
      initialCommitLimit: 800,
      soloedRefs: [],
    });
    expect(service.repoUi.get('/r2').soloedRefs).toEqual(['refs/heads/y']);
  });

  it('ignores undefined patch values', async () => {
    const { service } = harness();
    await service.repoUi.update('/r', { initialCommitLimit: 900 });
    const patch = { initialCommitLimit: undefined, hiddenRefs: ['a'] } as unknown as Parameters<
      typeof service.repoUi.update
    >[1];
    expect((await service.repoUi.update('/r', patch)).ok).toBe(true);
    expect(service.repoUi.get('/r').initialCommitLimit).toBe(900);
  });

  it('stores graph columns and filters', async () => {
    const { service } = harness();
    const r = await service.repoUi.update('/r', {
      graphColumns: [
        { id: 'sha', visible: true, width: 80 },
        { id: 'message', visible: true },
      ],
    });
    expect(r.ok).toBe(true);
    expect(service.repoUi.get('/r').graphColumns[0]).toEqual({
      id: 'sha',
      visible: true,
      width: 80,
    });
  });

  it('rejects out-of-range values and an empty key and leaves state unchanged', async () => {
    const { service } = harness();
    const low = await service.repoUi.update('/r', { initialCommitLimit: 10 });
    expect(!low.ok && low.error.code).toBe('InvalidArgument');
    const key = await service.repoUi.update('', {});
    expect(!key.ok && key.error.code).toBe('InvalidArgument');
    expect(service.repoUi.get('/r').initialCommitLimit).toBe(2000);
  });

  it('rejects invalid ref names in filters', async () => {
    const { service } = harness();
    const bad = { filters: { hidden: ['bad ref'], soloed: [] } } as unknown as Parameters<
      typeof service.repoUi.update
    >[1];
    const r = await service.repoUi.update('/r', bad);
    expect(!r.ok && r.error.code).toBe('InvalidArgument');
  });

  it('bounds the number of remembered repositories, dropping the oldest', async () => {
    const { service, store } = harness();
    const repos = Array.from({ length: REPO_UI_CAP }, (_, i) => ({
      key: `/r${String(i)}`,
      state: { initialCommitLimit: 1000 + i },
    }));
    store.simulateExternalChange(documentNames.repoUi, { schemaVersion: 1, repos });
    await service.load();
    await service.repoUi.update('/new', { initialCommitLimit: 700 });
    expect(service.repoUi.get('/new').initialCommitLimit).toBe(700);
    // The oldest entry was dropped (defaults again); the next one survived.
    expect(service.repoUi.get('/r0').initialCommitLimit).toBe(DEFAULT_INITIAL_COMMIT_LIMIT);
    expect(service.repoUi.get('/r1').initialCommitLimit).toBe(1001);
    const stored = await store.read(documentNames.repoUi);
    expect(stored.ok && (stored.value?.doc as { repos: unknown[] }).repos).toHaveLength(
      REPO_UI_CAP,
    );
  });

  it('works for a repository key that is __proto__', async () => {
    const { service } = harness();
    await service.repoUi.update('__proto__', { initialCommitLimit: 600 });
    expect(service.repoUi.get('__proto__').initialCommitLimit).toBe(600);
    expect(service.repoUi.get('other').initialCommitLimit).toBe(2000);
  });
});

describe('change events', () => {
  it('emits appstate.changed with the key after a local change, once', async () => {
    const { service } = harness();
    await service.load();
    const seen = track(service);
    await service.recents.touch('/a');
    await settle();
    expect(seen).toEqual([['recents']]);
  });

  it('does not emit for a no-op write or a failed write', async () => {
    const { service, store } = harness();
    await service.load();
    const seen = track(service);
    await service.recents.remove('/nothing');
    store.failNext('write', 'Io');
    const r = await service.recents.touch('/a');
    expect(!r.ok && r.error.code).toBe('Io');
    expect(service.recents.list()).toEqual([]);
    expect(seen).toEqual([]);
  });

  it('a throwing listener does not break persistence and is logged', async () => {
    const { service, logger } = harness();
    service.events.on('appstate.changed', () => {
      throw new Error('boom');
    });
    expect((await service.recents.touch('/a')).ok).toBe(true);
    expect(service.recents.list()).toHaveLength(1);
    expect(logger.find(/listener threw/)).toHaveLength(1);
  });

  it('reloads on an external change and emits appstate.changed', async () => {
    const { service, store } = harness();
    await service.load();
    const seen = track(service);
    store.simulateExternalChange(documentNames.recents, {
      schemaVersion: 1,
      items: [{ path: '/ext', lastOpenedAt: 5, missing: false }],
    });
    await settle();
    expect(service.recents.list().map((r) => r.path)).toEqual(['/ext']);
    expect(seen).toEqual([['recents']]);
  });

  it('reloads when another document key changes independently', async () => {
    const { service, store } = harness();
    await service.load();
    store.simulateExternalChange(documentNames.tabs, {
      schemaVersion: 1,
      items: [{ repoPath: '/t', order: 0 }],
    });
    await settle();
    expect(service.tabs.list()).toHaveLength(1);
    expect(service.recents.list()).toEqual([]);
  });

  it('resets to defaults when the document is deleted externally', async () => {
    const { service, store } = harness();
    await service.recents.touch('/a');
    await service.load();
    const seen = track(service);
    store.simulateExternalChange(documentNames.recents, null);
    await settle();
    expect(service.recents.list()).toEqual([]);
    expect(seen).toEqual([['recents']]);
  });

  it('an external change to an invalid document keeps working with defaults and reports', async () => {
    const { service, store, logger } = harness();
    await service.load();
    await service.recents.touch('/a');
    const seen = track(service);
    store.simulateExternalChange(documentNames.recents, { nonsense: true });
    await settle();
    expect(service.recents.list()).toEqual([]);
    expect(seen).toEqual([['recents']]);
    expect(logger.find(/reload failed/).length).toBeGreaterThan(0);
  });

  it('stops reacting after dispose', async () => {
    const { service, store } = harness();
    await service.load();
    const seen = track(service);
    service.dispose();
    service.dispose();
    store.simulateExternalChange(documentNames.recents, { schemaVersion: 1, items: [] });
    await settle();
    expect(seen).toEqual([]);
  });

  it('does not duplicate watchers when load is called twice', async () => {
    const { service, store } = harness();
    await service.load();
    await service.load();
    const seen = track(service);
    store.simulateExternalChange(documentNames.tabs, {
      schemaVersion: 1,
      items: [{ repoPath: '/t', order: 0 }],
    });
    await settle();
    expect(seen).toEqual([['tabs']]);
  });
});

describe('concurrency (stale writes)', () => {
  it('a stale write is rejected by the store, re-read and retried', async () => {
    const { service, store } = harness();
    await service.load();
    await service.recents.touch('/mine');
    // Another process wins the race.
    store.simulateExternalChange(documentNames.recents, {
      schemaVersion: 1,
      items: [{ path: '/theirs', lastOpenedAt: 1, missing: false }],
    });
    const r = await service.recents.touch('/mine2');
    expect(r.ok).toBe(true);
    expect(service.recents.list().map((x) => x.path)).toEqual(['/mine2', '/theirs']);
    const stored = await store.read(documentNames.recents);
    expect(stored.ok && (stored.value?.doc as { items: unknown[] }).items).toHaveLength(2);
  });

  it('gives up with Stale after repeated races', async () => {
    const { service, store } = harness();
    await service.load();
    const original = store.write.bind(store);
    let n = 0;
    store.write = async (name, doc, expected, o) => {
      // Someone else always writes first.
      store.simulateExternalChange(name, { schemaVersion: 1, items: [], n: n++ });
      return original(name, doc, expected, o);
    };
    const r = await service.recents.touch('/a');
    expect(!r.ok && r.error.code).toBe('Stale');
    expect(n).toBe(6);
  });

  it('two instances on one store converge through retries', async () => {
    const a = harness();
    const b = harness(a.store, a.clock);
    await a.service.load();
    await b.service.load();
    await Promise.all([
      a.service.recents.touch('/a'),
      b.service.recents.touch('/b'),
      a.service.favourites.add('/fa'),
      b.service.favourites.add('/fb'),
    ]);
    await settle();
    for (const s of [a.service, b.service]) {
      expect(
        s.recents
          .list()
          .map((r) => r.path)
          .sort(),
      ).toEqual(['/a', '/b']);
      expect(
        s.favourites
          .list()
          .map((r) => r.path)
          .sort(),
      ).toEqual(['/fa', '/fb']);
    }
  });

  it('serialises concurrent mutations of one service (no lost updates)', async () => {
    const { service } = harness();
    await Promise.all(
      Array.from({ length: 20 }, (_, i) => service.recents.touch(`/r${String(i)}`)),
    );
    expect(service.recents.list()).toHaveLength(20);
  });

  it('non-stale write errors are returned and state stays unchanged', async () => {
    const { service, store } = harness();
    store.failNext('write', 'Io');
    const r = await service.tabs.set([tab('/a', 0)]);
    expect(!r.ok && r.error.code).toBe('Io');
    expect(service.tabs.list()).toEqual([]);
    expect((await service.tabs.set([tab('/a', 0)])).ok).toBe(true);
  });

  it('a mutation honours cancellation', async () => {
    const { service, store } = harness();
    const c = new AbortController();
    c.abort();
    const r = await service.recents.touch('/a', undefined, { signal: c.signal });
    expect(!r.ok && r.error.code).toBe('Cancelled');
    expect(store.writes).toEqual([]);
  });

  it('a read error during stale recovery is returned', async () => {
    const { service, store } = harness();
    await service.load();
    store.simulateExternalChange(documentNames.recents, { schemaVersion: 1, items: [] });
    store.failNext('read', 'Io');
    const r = await service.recents.touch('/a');
    expect(!r.ok && r.error.code).toBe('Io');
  });
});

describe('corrupt and future documents', () => {
  it('invalid document: ParseError, .corrupt backup, defaults, and the key stays writable', async () => {
    const { service, store, clock, logger } = harness();
    const bad = { schemaVersion: 1, items: [{ path: 5 }] };
    store.simulateExternalChange(documentNames.recents, bad);
    const r = await service.load();
    expect(!r.ok && r.error.code).toBe('ParseError');
    const backupName = `${documentNames.recents}.corrupt-${String(clock.now())}`;
    const backup = await store.read(backupName);
    expect(backup.ok && backup.value?.doc).toEqual(bad);
    expect(service.recents.list()).toEqual([]);
    // The log names the backup and the concrete validation issue, not a message template.
    const warned = logger.find(/corrupt/)[0]?.fields;
    expect(warned?.['backup']).toBe(backupName);
    expect(warned?.['code']).toBe('ParseError');
    expect(String(warned?.['reason'])).toMatch(/string/i);
    expect(String(warned?.['reason'])).not.toContain('{reason}');
    // Other keys loaded fine and the corrupt one can be replaced.
    expect((await service.recents.touch('/fresh')).ok).toBe(true);
    const stored = await store.read(documentNames.recents);
    expect(stored.ok && (stored.value?.doc as { items: unknown[] }).items).toHaveLength(1);
  });

  it('an unmigratable v0 document is quarantined too', async () => {
    const { service, store, clock } = harness();
    store.simulateExternalChange(documentNames.tabs, 'a string');
    const r = await service.load();
    expect(!r.ok && r.error.code).toBe('ParseError');
    expect(store.version(`${documentNames.tabs}.corrupt-${String(clock.now())}`)).toBe(1);
  });

  it('only the corrupt key is reset; the other keys load', async () => {
    const { service, store } = harness();
    store.simulateExternalChange(documentNames.favourites, { schemaVersion: 1, items: 'x' });
    store.simulateExternalChange(documentNames.tabs, {
      schemaVersion: 1,
      items: [{ repoPath: '/ok', order: 0 }],
    });
    const r = await service.load();
    expect(r.ok).toBe(false);
    expect(service.tabs.list()).toHaveLength(1);
    expect(service.favourites.list()).toEqual([]);
  });

  it('a store-level ParseError (not JSON) is reported and blocks writes to that key', async () => {
    const { service, store } = harness();
    store.seedRaw(documentNames.recents, '{not json');
    const r = await service.load();
    expect(!r.ok && r.error.code).toBe('ParseError');
    const w = await service.recents.touch('/a');
    expect(!w.ok && w.error.code).toBe('ParseError');
    expect((await service.favourites.add('/a')).ok).toBe(true);
  });

  it('a block is lifted when the document becomes valid again', async () => {
    const { service, store } = harness();
    store.seedRaw(documentNames.recents, '{not json');
    await service.load();
    store.simulateExternalChange(documentNames.recents, { schemaVersion: 1, items: [] });
    await settle();
    expect((await service.recents.touch('/a')).ok).toBe(true);
  });

  it('a block is lifted when the document is deleted', async () => {
    const { service, store } = harness();
    store.seedRaw(documentNames.recents, '{not json');
    await service.load();
    store.simulateExternalChange(documentNames.recents, null);
    await settle();
    expect((await service.recents.touch('/a')).ok).toBe(true);
  });

  it('a document from a newer build is Unsupported, untouched and never overwritten', async () => {
    const { service, store } = harness();
    const future = { schemaVersion: 7, items: [{ whatever: true }] };
    store.simulateExternalChange(documentNames.tabs, future);
    const r = await service.load();
    expect(!r.ok && r.error.code).toBe('Unsupported');
    const w = await service.tabs.set([tab('/a', 0)]);
    expect(!w.ok && w.error.code).toBe('Unsupported');
    const stored = await store.read(documentNames.tabs);
    expect(stored.ok && stored.value?.doc).toEqual(future);
  });

  it('a failing backup write is logged and does not stop loading', async () => {
    const { service, store, logger } = harness();
    store.simulateExternalChange(documentNames.recents, { schemaVersion: 1, items: 3 });
    store.failNext('write', 'Io');
    const r = await service.load();
    expect(!r.ok && r.error.code).toBe('ParseError');
    expect(logger.find(/corrupt/)[0]?.fields['backupFailed']).toBe('Io');
  });
});

describe('migration on load', () => {
  it('upgrades a v0 document, keeps a backup and persists the upgrade', async () => {
    const { service, store } = harness();
    store.simulateExternalChange(documentNames.recents, [
      '/old/a',
      { path: '/old/b', lastOpened: 9 },
    ]);
    store.simulateExternalChange(documentNames.tabs, ['/t1', '/t2']);
    expect((await service.load()).ok).toBe(true);
    expect(service.recents.list().map((r) => r.path)).toEqual(['/old/a', '/old/b']);
    expect(service.tabs.list().map((t) => t.order)).toEqual([0, 1]);
    const stored = await store.read(documentNames.recents);
    expect(stored.ok && (stored.value?.doc as { schemaVersion: number }).schemaVersion).toBe(1);
    const backup = await store.read(`${documentNames.recents}.v0.bak`);
    expect(backup.ok && backup.value?.doc).toEqual(['/old/a', { path: '/old/b', lastOpened: 9 }]);
    // Subsequent writes use the upgraded version without a stale round trip.
    expect((await service.recents.touch('/new')).ok).toBe(true);
    expect(service.recents.list()[0]?.path).toBe('/new');
  });

  it('a failing upgrade write is logged and the migrated state is still used', async () => {
    const { service, store, logger } = harness();
    store.simulateExternalChange(documentNames.favourites, ['/f']);
    store.failNext('write', 'Io'); // the backup
    store.failNext('write', 'Io'); // the upgrade
    expect((await service.load()).ok).toBe(true);
    expect(service.favourites.list().map((f) => f.path)).toEqual(['/f']);
    expect(logger.find(/not persisted/)).toHaveLength(1);
    expect(logger.find(/backup failed/)).toHaveLength(1);
    // Writing later still works: the write carries the v0 document's version, so it replaces
    // the un-upgraded document with the migrated and modified one.
    expect((await service.favourites.add('/g')).ok).toBe(true);
    expect(service.favourites.list().map((f) => f.path)).toEqual(['/f', '/g']);
  });

  it('migrates a v0 repoUi document', async () => {
    const { service, store } = harness();
    store.simulateExternalChange(documentNames.repoUi, {
      '/my repo': { columns: ['graph', 'message'], hidden: ['refs/heads/x'], commitLimit: 1500 },
    });
    await service.load();
    const s = service.repoUi.get('/my repo');
    expect(s.initialCommitLimit).toBe(1500);
    expect(s.hiddenRefs).toEqual(['refs/heads/x']);
    expect(s.graphColumns.find((c) => c.id === 'author')?.visible).toBe(false);
  });
});

describe('before load', () => {
  it('mutations before load reconcile with stored state through the stale retry', async () => {
    const a = harness();
    await a.service.recents.touch('/stored');
    const b = harness(a.store, a.clock);
    expect((await b.service.recents.touch('/second')).ok).toBe(true);
    expect(b.service.recents.list().map((r) => r.path)).toEqual(['/second', '/stored']);
  });
});

describe('store contract', () => {
  it('uses the documented document names', () => {
    expect(documentNames).toEqual({
      recents: 'appstate/recents',
      favourites: 'appstate/favourites',
      tabs: 'appstate/tabs',
      repoUi: 'appstate/repo-ui',
    });
  });
  it('writes JSON-serialisable documents with a schemaVersion', async () => {
    const { service, store } = harness(new InMemoryDocumentStore());
    await service.tabs.set([tab('/a', 0)]);
    const r = await store.read(documentNames.tabs);
    expect(r.ok && r.value?.doc).toEqual({
      schemaVersion: 1,
      items: [{ repoPath: '/a', order: 0 }],
    });
  });
});
