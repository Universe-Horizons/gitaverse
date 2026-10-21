import { describe, expect, it } from 'vitest';

import { errCode, tick, unwrapOk } from '../__fixtures__/helpers.js';

import { InMemoryDocumentStore } from './in-memory-document-store.js';

describe('InMemoryDocumentStore', () => {
  it('reads null for a missing document', async () => {
    const s = new InMemoryDocumentStore();
    expect(unwrapOk(await s.read('settings'))).toBeNull();
    expect(s.version('settings')).toBeNull();
  });

  it('creates with expectedVersion null and bumps the version on every write (CAS)', async () => {
    const s = new InMemoryDocumentStore();
    expect(unwrapOk(await s.write('settings', { theme: 'dark' }, null))).toBe(1);
    expect(unwrapOk(await s.write('settings', { theme: 'light' }, 1))).toBe(2);
    expect(unwrapOk(await s.read('settings'))).toEqual({ doc: { theme: 'light' }, version: 2 });
    expect(s.writes).toEqual([
      { name: 'settings', version: 1 },
      { name: 'settings', version: 2 },
    ]);
  });

  it('refuses a stale expected version with Stale and keeps the stored document', async () => {
    const s = new InMemoryDocumentStore();
    unwrapOk(await s.write('d', { v: 1 }, null));
    const stale = await s.write('d', { v: 'lost' }, null);
    expect(errCode(stale)).toBe('Stale');
    if (!stale.ok) {
      expect(stale.error.details).toMatchObject({ expectedVersion: null, currentVersion: 1 });
    }
    expect(errCode(await s.write('d', { v: 'lost' }, 7))).toBe('Stale');
    expect(errCode(await s.write('new', {}, 1))).toBe('Stale');
    expect(unwrapOk(await s.read('d'))?.doc).toEqual({ v: 1 });
  });

  it('two writers racing on the same version: exactly one wins', async () => {
    const s = new InMemoryDocumentStore();
    unwrapOk(await s.write('j', [], null));
    const [a, b] = await Promise.all([s.write('j', ['a'], 1), s.write('j', ['b'], 1)]);
    expect([a.ok, b.ok].filter(Boolean)).toHaveLength(1);
    expect(s.version('j')).toBe(2);
  });

  it('returns fresh copies: callers never share objects with the store', async () => {
    const s = new InMemoryDocumentStore();
    const doc = { list: [1, 2] };
    unwrapOk(await s.write('d', doc, null));
    doc.list.push(3);
    const read1 = unwrapOk(await s.read('d'));
    expect(read1?.doc).toEqual({ list: [1, 2] });
    const read2 = unwrapOk(await s.read('d'));
    expect(read2?.doc).not.toBe(read1?.doc);
  });

  it('rejects values that are not JSON-serialisable', async () => {
    const s = new InMemoryDocumentStore();
    const cyclic: Record<string, unknown> = {};
    cyclic['self'] = cyclic;
    expect(errCode(await s.write('a', undefined, null))).toBe('InvalidArgument');
    expect(errCode(await s.write('a', () => 1, null))).toBe('InvalidArgument');
    expect(errCode(await s.write('a', 10n, null))).toBe('InvalidArgument');
    expect(errCode(await s.write('a', cyclic, null))).toBe('InvalidArgument');
    expect(s.version('a')).toBeNull();
  });

  it('accepts JSON primitives and unicode', async () => {
    const s = new InMemoryDocumentStore();
    unwrapOk(await s.write('n', null, null));
    unwrapOk(await s.write('s', 'héllo 😀', null));
    expect(unwrapOk(await s.read('n'))?.doc).toBeNull();
    expect(unwrapOk(await s.read('s'))?.doc).toBe('héllo 😀');
  });

  it('reports ParseError for stored invalid JSON', async () => {
    const s = new InMemoryDocumentStore();
    s.seedRaw('broken', '{"truncated":', 3);
    expect(errCode(await s.read('broken'))).toBe('ParseError');
    expect(s.version('broken')).toBe(3);
  });

  it('validates names', async () => {
    const s = new InMemoryDocumentStore();
    for (const bad of ['', '/abs', 'a/../b', '..', 'a//b', 'sp ace', 'a\\b', 'ü', 'a/']) {
      expect(errCode(await s.read(bad)), bad).toBe('InvalidArgument');
    }
    expect((await s.read('undo-journal/repo-1.v2')).ok).toBe(true);
    expect(errCode(await s.appendLine('../x', 'l'))).toBe('InvalidArgument');
  });

  describe('watch and external changes', () => {
    it('notifies watchers in a microtask after a write', async () => {
      const s = new InMemoryDocumentStore();
      let n = 0;
      s.watch('d', () => n++);
      unwrapOk(await s.write('d', 1, null));
      await tick();
      expect(n).toBe(1);
    });

    it('simulateExternalChange bumps the version, notifies and makes CAS fail', async () => {
      const s = new InMemoryDocumentStore();
      unwrapOk(await s.write('settings', { a: 1 }, null));
      let notified = 0;
      s.watch('settings', () => notified++);
      s.simulateExternalChange('settings', { a: 2 });
      await tick();
      expect(notified).toBe(1);
      expect(unwrapOk(await s.read('settings'))).toEqual({ doc: { a: 2 }, version: 2 });
      expect(errCode(await s.write('settings', { a: 3 }, 1))).toBe('Stale');
      expect(s.writes.at(-1)).toEqual({ name: 'settings', version: 2 });
    });

    it('simulateExternalChange with null deletes the document', async () => {
      const s = new InMemoryDocumentStore();
      unwrapOk(await s.write('d', 1, null));
      let n = 0;
      s.watch('d', () => n++);
      s.simulateExternalChange('d', null);
      await tick();
      expect(n).toBe(1);
      expect(unwrapOk(await s.read('d'))).toBeNull();
      expect(unwrapOk(await s.write('d', 2, null))).toBe(1);
    });

    it('only watchers of the changed name are called; release stops them', async () => {
      const s = new InMemoryDocumentStore();
      const calls: string[] = [];
      const cb = (): void => {
        calls.push('a');
      };
      const r1 = s.watch('a', cb);
      s.watch('a', cb);
      s.watch('b', () => calls.push('b'));
      s.simulateExternalChange('a', 1);
      await tick();
      expect(calls).toEqual(['a', 'a']);
      r1.release();
      r1.release();
      s.simulateExternalChange('a', 2);
      await tick();
      expect(calls).toEqual(['a', 'a', 'a']);
    });

    it('a failed write does not notify', async () => {
      const s = new InMemoryDocumentStore();
      let n = 0;
      s.watch('d', () => n++);
      expect((await s.write('d', 1, 5)).ok).toBe(false);
      await tick();
      expect(n).toBe(0);
    });
  });

  describe('line logs', () => {
    it('appends and reads lines in order; missing logs are empty', async () => {
      const s = new InMemoryDocumentStore();
      expect(unwrapOk(await s.readLines('journal'))).toEqual([]);
      unwrapOk(await s.appendLine('journal', '{"op":1}'));
      unwrapOk(await s.appendLine('journal', ''));
      unwrapOk(await s.appendLine('journal', 'ünïcode 😀'));
      expect(unwrapOk(await s.readLines('journal'))).toEqual(['{"op":1}', '', 'ünïcode 😀']);
    });

    it('rejects line breaks (LF and CR)', async () => {
      const s = new InMemoryDocumentStore();
      expect(errCode(await s.appendLine('j', 'a\nb'))).toBe('InvalidArgument');
      expect(errCode(await s.appendLine('j', 'a\r'))).toBe('InvalidArgument');
      expect(unwrapOk(await s.readLines('j'))).toEqual([]);
    });

    it('drops a torn last line, which the next append supersedes', async () => {
      const s = new InMemoryDocumentStore();
      unwrapOk(await s.appendLine('j', 'one'));
      s.simulateTornLine('j', '{"half');
      expect(unwrapOk(await s.readLines('j'))).toEqual(['one']);
      unwrapOk(await s.appendLine('j', 'two'));
      expect(unwrapOk(await s.readLines('j'))).toEqual(['one', 'two']);
    });

    it('readLines returns a copy', async () => {
      const s = new InMemoryDocumentStore();
      unwrapOk(await s.appendLine('j', 'x'));
      const lines = unwrapOk(await s.readLines('j'));
      expect(Object.isFrozen(lines) || Array.isArray(lines)).toBe(true);
      (lines as string[]).push('mutated');
      expect(unwrapOk(await s.readLines('j'))).toEqual(['x']);
    });

    it('handles many lines', async () => {
      const s = new InMemoryDocumentStore();
      for (let i = 0; i < 2000; i++) unwrapOk(await s.appendLine('big', String(i)));
      const lines = unwrapOk(await s.readLines('big'));
      expect(lines).toHaveLength(2000);
      expect(lines[1999]).toBe('1999');
    });
  });

  it('failNext injects one failure per call, per operation', async () => {
    const s = new InMemoryDocumentStore();
    s.failNext('write', 'Io');
    s.failNext('read', 'Io');
    s.failNext('appendLine', 'Io');
    s.failNext('readLines', 'Timeout');
    expect(errCode(await s.write('d', 1, null))).toBe('Io');
    expect(s.version('d')).toBeNull();
    expect(errCode(await s.read('d'))).toBe('Io');
    expect(errCode(await s.appendLine('l', 'x'))).toBe('Io');
    expect(errCode(await s.readLines('l'))).toBe('Timeout');
    expect(unwrapOk(await s.write('d', 1, null))).toBe(1);
    expect(unwrapOk(await s.readLines('l'))).toEqual([]);
  });

  it('every operation honours an aborted signal', async () => {
    const s = new InMemoryDocumentStore();
    const ac = new AbortController();
    ac.abort();
    const o = { signal: ac.signal };
    expect(errCode(await s.read('d', o))).toBe('Cancelled');
    expect(errCode(await s.write('d', 1, null, o))).toBe('Cancelled');
    expect(errCode(await s.appendLine('d', 'x', o))).toBe('Cancelled');
    expect(errCode(await s.readLines('d', o))).toBe('Cancelled');
    expect(s.version('d')).toBeNull();
  });
});
