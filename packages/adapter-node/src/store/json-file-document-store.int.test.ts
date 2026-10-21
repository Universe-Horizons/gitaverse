import { join } from 'node:path';

import { afterEach, beforeEach, describe, expect, it } from 'vitest';

import {
  collect,
  eventually,
  makeTempDir,
  nodeScript,
  recordingLogger,
} from '../__fixtures__/helpers.js';
import { NodeFileSystem } from '../fs/node-file-system.js';
import { NodeProcessSpawner } from '../process/node-process-spawner.js';
import { NodeFileWatcher } from '../watch/node-file-watcher.js';

import { JsonFileDocumentStore } from './json-file-document-store.js';

describe('JsonFileDocumentStore with a real watcher and another process', () => {
  let tmp: { readonly path: string; dispose(): Promise<void> };
  beforeEach(async () => {
    tmp = await makeTempDir();
  });
  afterEach(async () => {
    await tmp.dispose();
  });

  it('notifies when another process writes the document through its own store', async () => {
    const dir = join(tmp.path, 'app data');
    const store = new JsonFileDocumentStore(
      dir,
      new NodeFileSystem(),
      new NodeFileWatcher(recordingLogger().logger),
    );
    expect(await store.write('settings', { theme: 'dark' }, null)).toEqual({ ok: true, value: 1 });
    let calls = 0;
    const w = store.watch('settings', () => calls++);
    try {
      // The other process does what a second store instance does: an atomic replace.
      const script = `
        const fs = require('node:fs'); const path = require('node:path');
        const file = path.join(process.env.DIR, 'settings.json');
        const tmp = file + '.ext.tmp';
        fs.writeFileSync(tmp, JSON.stringify({ version: 2, doc: { theme: 'light' } }));
        fs.renameSync(tmp, file);`;
      let attempts = 0;
      await eventually(
        async () => {
          if (calls > 0) return true;
          if (attempts++ % 10 === 0) {
            const r = new NodeProcessSpawner().spawn(nodeScript(script, { DIR: dir }));
            if (!r.ok) throw new Error('spawn failed');
            await collect(r.value.stdout);
            await r.value.exit;
          }
          return false;
        },
        { timeoutMs: 5000, intervalMs: 50, message: 'no external change notification' },
      );
      expect(await store.read('settings')).toEqual({
        ok: true,
        value: { doc: { theme: 'light' }, version: 2 },
      });
      const stale = await store.write('settings', { theme: 'mine' }, 1);
      expect(!stale.ok && stale.error.code).toBe('Stale');
      // Our own write notifies exactly once even though the watcher sees it too.
      const before = calls;
      expect((await store.write('settings', { theme: 'mine' }, 2)).ok).toBe(true);
      await new Promise((r) => setTimeout(r, 300));
      expect(calls).toBe(before + 1);
    } finally {
      w.release();
    }
  });

  it('appended journal lines survive a reopen', async () => {
    const dir = join(tmp.path, 'store');
    const a = new JsonFileDocumentStore(dir, new NodeFileSystem());
    for (let i = 0; i < 100; i++) await a.appendLine('undo-journal/repo', JSON.stringify({ i }));
    const b = new JsonFileDocumentStore(dir, new NodeFileSystem());
    const lines = await b.readLines('undo-journal/repo');
    expect(lines.ok && lines.value.length).toBe(100);
    expect(lines.ok && lines.value[99]).toBe('{"i":99}');
  });
});
