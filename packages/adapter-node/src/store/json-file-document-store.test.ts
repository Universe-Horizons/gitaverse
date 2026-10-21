import { appendFile, mkdir, readFile, readdir, writeFile } from 'node:fs/promises';
import { join } from 'node:path';

import * as fc from 'fast-check';
import { afterEach, beforeEach, describe, expect, it } from 'vitest';

import { AppError } from '@git-averse/kernel';
import type { DocumentStorePort } from '@git-averse/ports';

import { eventually, makeTempDir, ManualWatcher } from '../__fixtures__/helpers.js';
import { MemoryFileSystem } from '../__fixtures__/memory-fs.js';
import { NodeFileSystem } from '../fs/node-file-system.js';

import { JsonFileDocumentStore, isValidDocumentName } from './json-file-document-store.js';

let tmp: { readonly path: string; dispose(): Promise<void> };
beforeEach(async () => {
  tmp = await makeTempDir();
});
afterEach(async () => {
  await tmp.dispose();
});

const flush = (): Promise<void> => new Promise((r) => setTimeout(r, 20));

describe('document names', () => {
  it.each(['settings', 'undo-journal/abc123', 'a.b_c-d', 'x/y/z', 'v1.2'])('accepts %s', (n) => {
    expect(isValidDocumentName(n)).toBe(true);
  });
  it.each([
    '',
    '/abs',
    'trail/',
    'a//b',
    '../x',
    'a/../b',
    '.',
    'a/./b',
    'sp ace',
    'ü',
    'a\\b',
    'a:b',
    'nul\0',
  ])('rejects %j', (n) => {
    expect(isValidDocumentName(n)).toBe(false);
  });
  it('property: valid names never escape the store directory', () => {
    fc.assert(
      fc.property(fc.string({ maxLength: 30 }), (n) => {
        if (!isValidDocumentName(n)) return;
        expect(n.split('/')).not.toContain('..');
        expect(n.startsWith('/')).toBe(false);
      }),
    );
  });
});

/** Behaviour every backing FileSystemPort must give the store. */
function storeBehaviour(make: () => { store: DocumentStorePort; dir: string }): void {
  it('read of a missing document is null', async () => {
    const { store } = make();
    expect(await store.read('settings')).toEqual({ ok: true, value: null });
  });

  it('versions start at 1 and increment on every write', async () => {
    const { store } = make();
    expect(await store.write('settings', { theme: 'dark' }, null)).toEqual({ ok: true, value: 1 });
    expect(await store.read('settings')).toEqual({
      ok: true,
      value: { doc: { theme: 'dark' }, version: 1 },
    });
    expect(await store.write('settings', { theme: 'light' }, 1)).toEqual({ ok: true, value: 2 });
    expect(await store.read('settings')).toEqual({
      ok: true,
      value: { doc: { theme: 'light' }, version: 2 },
    });
  });

  it('rejects a stale expectedVersion with Stale and keeps the stored document', async () => {
    const { store } = make();
    await store.write('settings', { a: 1 }, null);
    await store.write('settings', { a: 2 }, 1);
    const stale = await store.write('settings', { a: 'lost' }, 1);
    expect(!stale.ok && stale.error.code).toBe('Stale');
    expect(!stale.ok && stale.error.retryable).toBe(true);
    expect(!stale.ok && stale.error.details).toMatchObject({
      expectedVersion: 1,
      actualVersion: 2,
    });
    const create = await store.write('settings', {}, null);
    expect(!create.ok && create.error.code).toBe('Stale');
    const missing = await store.write('other', {}, 3);
    expect(!missing.ok && missing.error.code).toBe('Stale');
    expect(await store.read('settings')).toEqual({
      ok: true,
      value: { doc: { a: 2 }, version: 2 },
    });
  });

  it('concurrent writers with the same expectedVersion: exactly one wins', async () => {
    const { store } = make();
    await store.write('doc', 0, null);
    const results = await Promise.all(
      Array.from({ length: 10 }, (_, i) => store.write('doc', i, 1)),
    );
    expect(results.filter((r) => r.ok)).toHaveLength(1);
    expect(results.filter((r) => !r.ok && r.error.code === 'Stale')).toHaveLength(9);
    const r = await store.read('doc');
    expect(r.ok && r.value?.version).toBe(2);
  });

  it('stores any JSON value, including unicode, nested names and null', async () => {
    const { store } = make();
    const docs: readonly unknown[] = [
      null,
      0,
      'ü 文 😀',
      [1, [2]],
      { a: { b: [true, false] }, 'k\n': 'v\r\n' },
    ];
    for (const [i, d] of docs.entries()) {
      const name = `nested/dir${String(i)}/doc`;
      expect((await store.write(name, d, null)).ok).toBe(true);
      expect(await store.read(name)).toEqual({ ok: true, value: { doc: d, version: 1 } });
    }
  });

  it('property: read after write returns the written JSON value', async () => {
    const { store } = make();
    let version: number | null = null;
    await fc.assert(
      fc.asyncProperty(fc.jsonValue(), async (value) => {
        const w = await store.write('prop', value, version);
        expect(w.ok).toBe(true);
        if (w.ok) version = w.value;
        const r = await store.read('prop');
        expect(r.ok && r.value?.doc).toEqual(JSON.parse(JSON.stringify(value)));
      }),
      { numRuns: 50 },
    );
  });

  it('rejects values JSON cannot represent with InvalidArgument', async () => {
    const { store } = make();
    const cyclic: Record<string, unknown> = {};
    cyclic['self'] = cyclic;
    for (const bad of [undefined, () => 1, Symbol('s'), 10n, cyclic]) {
      const r = await store.write('bad', bad, null);
      expect(!r.ok && r.error.code).toBe('InvalidArgument');
    }
    expect(await store.read('bad')).toEqual({ ok: true, value: null });
  });

  it('rejects invalid names on every method', async () => {
    const { store } = make();
    for (const r of [
      await store.read('../escape'),
      await store.write('/abs', 1, null),
      await store.appendLine('a//b', 'x'),
      await store.readLines(''),
    ]) {
      expect(!r.ok && r.error.code).toBe('InvalidArgument');
    }
    expect(() => store.watch('../x', () => undefined)).toThrow();
  });

  it('appends JSONL lines in order and reads them back', async () => {
    const { store } = make();
    expect(await store.readLines('journal/repo')).toEqual({ ok: true, value: [] });
    for (const line of ['{"n":1}', '{"n":2}', '', '{"s":"ü 文"}']) {
      expect((await store.appendLine('journal/repo', line)).ok).toBe(true);
    }
    expect(await store.readLines('journal/repo')).toEqual({
      ok: true,
      value: ['{"n":1}', '{"n":2}', '', '{"s":"ü 文"}'],
    });
  });

  it('rejects lines with line breaks', async () => {
    const { store } = make();
    for (const bad of ['a\nb', 'a\r', '\r\n']) {
      const r = await store.appendLine('log', bad);
      expect(!r.ok && r.error.code).toBe('InvalidArgument');
    }
    expect(await store.readLines('log')).toEqual({ ok: true, value: [] });
  });

  it('concurrent appends keep every line intact', async () => {
    const { store } = make();
    await Promise.all(
      Array.from({ length: 50 }, (_, i) => store.appendLine('log', `line-${String(i)}`)),
    );
    const r = await store.readLines('log');
    expect(r.ok && [...r.value].sort()).toEqual(
      Array.from({ length: 50 }, (_, i) => `line-${String(i)}`).sort(),
    );
  });

  it('a document and a log of the same name are independent', async () => {
    const { store } = make();
    await store.write('same', { d: 1 }, null);
    await store.appendLine('same', 'l1');
    expect(await store.read('same')).toEqual({ ok: true, value: { doc: { d: 1 }, version: 1 } });
    expect(await store.readLines('same')).toEqual({ ok: true, value: ['l1'] });
  });

  it('notifies watchers once per write through the store, until released', async () => {
    const { store } = make();
    let calls = 0;
    let other = 0;
    const w = store.watch('settings', () => calls++);
    const w2 = store.watch('other', () => other++);
    await store.write('settings', 1, null);
    await store.write('settings', 2, 1);
    await store.appendLine('settings', 'x');
    await flush();
    expect(calls).toBe(3);
    expect(other).toBe(0);
    w.release();
    w.release();
    await store.write('settings', 3, 2);
    expect(calls).toBe(3);
    w2.release();
  });

  it('the same callback registered twice is called twice; releasing one keeps the other', async () => {
    const { store } = make();
    let calls = 0;
    const cb = (): void => {
      calls++;
    };
    const a = store.watch('n', cb);
    const b = store.watch('n', cb);
    await store.write('n', 1, null);
    expect(calls).toBe(2);
    a.release();
    await store.write('n', 2, 1);
    expect(calls).toBe(3);
    b.release();
  });
}

describe('JsonFileDocumentStore on NodeFileSystem', () => {
  storeBehaviour(() => {
    const dir = join(tmp.path, 'app data');
    return { store: new JsonFileDocumentStore(dir, new NodeFileSystem()), dir };
  });

  it('stores documents as <name>.json envelopes and logs as <name>.jsonl', async () => {
    const dir = join(tmp.path, 'store');
    const store = new JsonFileDocumentStore(dir, new NodeFileSystem());
    await store.write('undo-journal/r1', { x: 1 }, null);
    await store.appendLine('undo-journal/r1', 'a');
    expect(JSON.parse(await readFile(join(dir, 'undo-journal', 'r1.json'), 'utf8'))).toEqual({
      version: 1,
      doc: { x: 1 },
    });
    expect(await readFile(join(dir, 'undo-journal', 'r1.jsonl'), 'utf8')).toBe('a\n');
    expect((await readdir(join(dir, 'undo-journal'))).sort()).toEqual(['r1.json', 'r1.jsonl']);
  });

  it('reports ParseError for corrupt or foreign files', async () => {
    const dir = join(tmp.path, 'store');
    await mkdir(dir, { recursive: true });
    const store = new JsonFileDocumentStore(dir, new NodeFileSystem());
    const cases: Record<string, string> = {
      notjson: '{"version": 1, "doc"',
      array: '[1,2]',
      noversion: '{"doc": 1}',
      badversion: '{"version": 0, "doc": 1}',
      fraction: '{"version": 1.5, "doc": 1}',
      nodoc: '{"version": 3}',
      scalar: '42',
    };
    for (const [name, content] of Object.entries(cases)) {
      await writeFile(join(dir, `${name}.json`), content);
      const r = await store.read(name);
      expect(!r.ok && r.error.code, name).toBe('ParseError');
      const w = await store.write(name, {}, null);
      expect(!w.ok && w.error.code, name).toBe('ParseError');
    }
  });

  it('drops a torn last line on read and repairs it before the next append', async () => {
    const dir = join(tmp.path, 'store');
    await mkdir(dir, { recursive: true });
    await writeFile(join(dir, 'log.jsonl'), '{"a":1}\n{"b":2}\n{"torn":');
    const store = new JsonFileDocumentStore(dir, new NodeFileSystem());
    expect(await store.readLines('log')).toEqual({ ok: true, value: ['{"a":1}', '{"b":2}'] });
    await store.appendLine('log', '{"c":3}');
    expect(await readFile(join(dir, 'log.jsonl'), 'utf8')).toBe('{"a":1}\n{"b":2}\n{"c":3}\n');
    await writeFile(join(dir, 'only.jsonl'), 'no newline at all');
    expect(await store.readLines('only')).toEqual({ ok: true, value: [] });
    await store.appendLine('only', 'first');
    expect(await store.readLines('only')).toEqual({ ok: true, value: ['first'] });
  });

  it('reports Io when the directory cannot be created', async () => {
    await writeFile(join(tmp.path, 'file'), '');
    const store = new JsonFileDocumentStore(join(tmp.path, 'file', 'sub'), new NodeFileSystem());
    const w = await store.write('x', 1, null);
    expect(w.ok).toBe(false);
    const a = await store.appendLine('x', 'l');
    expect(a.ok).toBe(false);
    // Below a regular file nothing can exist: reads see an absent document (ENOTDIR → NotFound).
    expect(await store.read('x')).toEqual({ ok: true, value: null });
    expect(await store.readLines('x')).toEqual({ ok: true, value: [] });
  });

  it('honours cancellation', async () => {
    const store = new JsonFileDocumentStore(tmp.path, new NodeFileSystem());
    const signal = AbortSignal.abort();
    const w = await store.write('x', 1, null, { signal });
    expect(!w.ok && w.error.code).toBe('Cancelled');
    const a = await store.appendLine('x', 'l', { signal });
    expect(!a.ok && a.error.code).toBe('Cancelled');
    expect(await readdir(tmp.path)).toEqual([]);
  });

  it('notifies on external changes reported by the watcher, deduplicating its own writes', async () => {
    const dir = join(tmp.path, 'store');
    const watcher = new ManualWatcher();
    const store = new JsonFileDocumentStore(dir, new NodeFileSystem(), watcher);
    let calls = 0;
    const w = store.watch('settings', () => calls++);
    await eventually(() => watcher.subscribers === 1);
    // Our own write: notified once in-process; the echo from the watcher is ignored.
    await store.write('settings', { a: 1 }, null);
    watcher.emit([join(dir, 'settings.json')]);
    await flush();
    expect(calls).toBe(1);
    // Another process writes version 2.
    await writeFile(join(dir, 'settings.json'), JSON.stringify({ version: 2, doc: { a: 2 } }));
    watcher.emit([
      join(dir, 'settings.json'),
      join(dir, '.settings.json.1.2.tmp'),
      join(dir, 'unrelated.txt'),
    ]);
    await eventually(() => calls === 2);
    // An external append to the log of the same name.
    await appendFile(join(dir, 'settings.jsonl'), 'ext\n');
    watcher.emit([join(dir, 'settings.jsonl')]);
    await eventually(() => calls === 3);
    // Overflow re-checks every watched name; nothing changed, so no notification.
    watcher.emit([], true);
    await flush();
    expect(calls).toBe(3);
    await writeFile(join(dir, 'settings.json'), JSON.stringify({ version: 3, doc: {} }));
    watcher.emit([], true);
    await eventually(() => calls === 4);
    w.release();
    expect(watcher.subscribers).toBe(0);
    await writeFile(join(dir, 'settings.json'), JSON.stringify({ version: 4, doc: {} }));
    watcher.emit([join(dir, 'settings.json')]);
    await flush();
    expect(calls).toBe(4);
  });

  it('stops the external watch that is still starting when the last listener leaves', async () => {
    const watcher = new ManualWatcher();
    const store = new JsonFileDocumentStore(join(tmp.path, 's'), new NodeFileSystem(), watcher);
    store.watch('a', () => undefined).release();
    await flush();
    expect(watcher.subscribers).toBe(0);
    const again = store.watch('a', () => undefined);
    await eventually(() => watcher.subscribers === 1);
    // The first watch was cancelled before it subscribed.
    expect(watcher.watchCalls).toBe(1);
    again.release();
  });
});

describe('JsonFileDocumentStore on another FileSystemPort (atomic-rewrite fallback)', () => {
  storeBehaviour(() => ({
    store: new JsonFileDocumentStore('/data', new MemoryFileSystem()),
    dir: '/data',
  }));

  it('appends by rewriting the log atomically and drops a torn tail', async () => {
    const fs = new MemoryFileSystem();
    await fs.mkdirp('/data');
    await fs.writeFileAtomic('/data/log.jsonl', 'a\nto');
    const store = new JsonFileDocumentStore('/data', fs);
    await store.appendLine('log', 'b');
    expect(await fs.readText('/data/log.jsonl')).toEqual({ ok: true, value: 'a\nb\n' });
  });

  it('propagates write failures', async () => {
    const fs = new MemoryFileSystem();
    const store = new JsonFileDocumentStore('/data', fs);
    const io = AppError.create({ code: 'Io', message: { key: 'k', fallback: 'disk full' } });
    fs.failNextWrite = io;
    expect(await store.write('d', 1, null)).toEqual({ ok: false, error: io });
    fs.failNextWrite = io;
    expect(await store.appendLine('d', 'x')).toEqual({ ok: false, error: io });
    expect(await store.read('d')).toEqual({ ok: true, value: null });
  });
});
