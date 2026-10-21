/**
 * Integration: two AppStateService instances over a real JsonFileDocumentStore on a temp dir see
 * each other's writes through the file watcher.
 */
import { mkdir, mkdtemp, readFile, readdir, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';

import { afterEach, beforeEach, describe, expect, it } from 'vitest';

// Lives in host-node (the composition root) because application may not import adapter-node,
// not even from tests (package-graph.json); the spec asks for a real JsonFileDocumentStore run.
import { JsonFileDocumentStore, NodeFileSystem, NodeFileWatcher } from '@git-averse/adapter-node';
import { AppStateService, type AppStateKey } from '@git-averse/application';
import { createLogger } from '@git-averse/kernel';
import { FakeClock, eventually } from '@git-averse/testing';

interface Instance {
  readonly service: AppStateService;
  readonly events: (readonly AppStateKey[])[];
}

describe('AppStateService on JsonFileDocumentStore', () => {
  let dir: string;
  const cleanups: (() => void)[] = [];

  beforeEach(async () => {
    dir = await mkdtemp(join(tmpdir(), 'git-averse app state '));
  });
  afterEach(async () => {
    for (const c of cleanups.splice(0)) c();
    await rm(dir, { recursive: true, force: true });
  });

  function open(): Instance {
    const logger = createLogger([], 'silent');
    const watcher = new NodeFileWatcher(logger);
    const store = new JsonFileDocumentStore(dir, new NodeFileSystem(), watcher);
    const service = new AppStateService(store, new FakeClock(), logger);
    const events: (readonly AppStateKey[])[] = [];
    service.events.on('appstate.changed', (e) => events.push(e.keys));
    cleanups.push(() => {
      service.dispose();
    });
    return { service, events };
  }

  let probes = 0;

  /**
   * The adapter arms its OS watcher asynchronously after `watch`, and a change made before it is
   * armed is never reported: `writer` writes probes until `reader` observes one of them. Each
   * call uses a fresh key, so a value left by an earlier call can never satisfy the check.
   */
  async function untilWatching(writer: Instance, reader: Instance): Promise<void> {
    const key = `probe-${String(probes++)}`;
    for (let i = 0; i < 40; i++) {
      const limit = 500 + i;
      const w = await writer.service.repoUi.update(key, { initialCommitLimit: limit });
      expect(w.ok).toBe(true);
      const seen = await eventually(
        () => reader.service.repoUi.get(key).initialCommitLimit === limit,
        { timeoutMs: 250 },
      ).then(
        () => true,
        () => false,
      );
      if (seen) return;
    }
    throw new Error('the file watcher never reported a change');
  }

  it('concurrent instances see each other writes via watch', async () => {
    const a = open();
    const b = open();
    expect((await a.service.load()).ok).toBe(true);
    expect((await b.service.load()).ok).toBe(true);
    await untilWatching(a, b);
    await untilWatching(b, a);

    expect((await a.service.recents.touch('/work/my repo')).ok).toBe(true);
    await eventually(() => b.service.recents.list()[0]?.path === '/work/my repo');
    expect(b.events.some((k) => k.includes('recents'))).toBe(true);

    expect((await b.service.tabs.set([{ repoPath: '/work/my repo', order: 0 }])).ok).toBe(true);
    await eventually(() => a.service.tabs.list().length === 1);
    expect(a.service.tabs.list()[0]?.repoPath).toBe('/work/my repo');

    // The adapter's cross-process write is read-then-rename, so truly simultaneous writes to one
    // document can lose an update; the instances take turns on a key and overlap on different keys.
    expect((await a.service.favourites.add('/fa')).ok).toBe(true);
    await eventually(() => b.service.favourites.list().some((f) => f.path === '/fa'));
    const [fb, ui] = await Promise.all([
      b.service.favourites.add('/fb'),
      a.service.repoUi.update('/work/my repo', { initialCommitLimit: 600 }),
    ]);
    expect(fb.ok).toBe(true);
    expect(ui.ok).toBe(true);
    await eventually(() => a.service.favourites.list().length === 2);
    expect(a.service.favourites.list().map((f) => f.path)).toEqual(['/fa', '/fb']);
    await eventually(() => b.service.repoUi.get('/work/my repo').initialCommitLimit === 600);
  });

  it('a new instance restores what an earlier one persisted', async () => {
    const first = open();
    await first.service.load();
    await first.service.recents.touch('C:\\Users\\Ana\\repo');
    await first.service.repoUi.update('k', { hiddenRefs: ['refs/heads/x'] });
    first.service.dispose();
    const second = open();
    expect((await second.service.load()).ok).toBe(true);
    expect(second.service.recents.list()[0]?.path).toBe('C:\\Users\\Ana\\repo');
    expect(second.service.repoUi.get('k').hiddenRefs).toEqual(['refs/heads/x']);
  });

  it('upgrades a legacy v0 file on disk and persists the upgrade', async () => {
    await mkdir(join(dir, 'appstate'), { recursive: true });
    await writeFile(
      join(dir, 'appstate', 'recents.json'),
      JSON.stringify({ version: 4, doc: ['/old/one', { path: '/old/two', lastOpened: 77 }] }),
    );
    const { service } = open();
    expect((await service.load()).ok).toBe(true);
    expect(service.recents.list()).toEqual([
      { path: '/old/one', lastOpenedAt: 0, missing: false },
      { path: '/old/two', lastOpenedAt: 77, missing: false },
    ]);
    const onDisk = JSON.parse(await readFile(join(dir, 'appstate', 'recents.json'), 'utf8')) as {
      version: number;
      doc: { schemaVersion: number };
    };
    expect(onDisk.version).toBe(5);
    expect(onDisk.doc.schemaVersion).toBe(1);
    const backup = JSON.parse(
      await readFile(join(dir, 'appstate', 'recents.v0.bak.json'), 'utf8'),
    ) as { doc: unknown };
    expect(backup.doc).toEqual(['/old/one', { path: '/old/two', lastOpened: 77 }]);
  });

  it('quarantines a schema-invalid file next to the original and keeps working', async () => {
    await mkdir(join(dir, 'appstate'), { recursive: true });
    await writeFile(
      join(dir, 'appstate', 'tabs.json'),
      JSON.stringify({ version: 1, doc: { schemaVersion: 1, items: 'nope' } }),
    );
    const { service } = open();
    const r = await service.load();
    expect(!r.ok && r.error.code).toBe('ParseError');
    const files = await readdir(join(dir, 'appstate'));
    expect(files.some((f) => f.startsWith('tabs.corrupt-'))).toBe(true);
    expect((await service.tabs.set([{ repoPath: '/a b', order: 0 }])).ok).toBe(true);
    const onDisk = JSON.parse(await readFile(join(dir, 'appstate', 'tabs.json'), 'utf8')) as {
      version: number;
      doc: { items: unknown[] };
    };
    expect(onDisk.version).toBe(2);
    expect(onDisk.doc.items).toHaveLength(1);
  });

  it('reports a file that is not JSON as ParseError', async () => {
    await mkdir(join(dir, 'appstate'), { recursive: true });
    await writeFile(join(dir, 'appstate', 'favourites.json'), '{broken');
    const { service } = open();
    const r = await service.load();
    expect(!r.ok && r.error.code).toBe('ParseError');
    const w = await service.favourites.add('/x');
    expect(!w.ok && w.error.code).toBe('ParseError');
    expect(await readFile(join(dir, 'appstate', 'favourites.json'), 'utf8')).toBe('{broken');
  });
});
