import { describe, expect, it } from 'vitest';
import { z } from 'zod';

import { ok, err, AppError } from '@git-averse/kernel';
import { FakeClock, InMemoryDocumentStore, RecordingLogger } from '@git-averse/testing';

import { settle } from '../__fixtures__/harness.js';

import { DocumentSlot } from './doc-slot.js';

interface Doc {
  readonly schemaVersion: number;
  readonly items: readonly string[];
}
const schema = z.object({ schemaVersion: z.number().int(), items: z.array(z.string()) }).strict();

function make(store = new InMemoryDocumentStore()) {
  const clock = new FakeClock();
  const logger = new RecordingLogger();
  const slot = new DocumentSlot<Doc>({
    store,
    clock,
    logger,
    name: 'test/doc',
    label: 'test',
    schema: schema as z.ZodType<Doc, z.ZodTypeDef, unknown>,
    empty: () => ({ schemaVersion: 1, items: [] }),
    currentVersion: 1,
  });
  return { store, clock, logger, slot };
}
const add = (s: string) => (d: Doc) => ok({ ...d, items: [...d.items, s] });

describe('DocumentSlot', () => {
  it('starts empty and loads nothing from an empty store', async () => {
    const { slot, store } = make();
    expect(await slot.load()).toEqual({ ok: true, value: false });
    expect(slot.value.items).toEqual([]);
    expect(store.writes).toEqual([]);
  });

  it('writes with expectedVersion null first and then increments', async () => {
    const { slot, store } = make();
    expect((await slot.update(add('a'))).ok).toBe(true);
    expect((await slot.update(add('b'))).ok).toBe(true);
    expect(store.writes.map((w) => w.version)).toEqual([1, 2]);
    expect(slot.value.items).toEqual(['a', 'b']);
  });

  it('does not write when nothing changes', async () => {
    const { slot, store } = make();
    expect(await slot.update((d) => ok(d))).toEqual({ ok: true, value: false });
    expect(store.writes).toEqual([]);
  });

  it('keeps the old value when the mutation fails or the write fails', async () => {
    const { slot, store } = make();
    await slot.update(add('a'));
    const bad = await slot.update(() =>
      err(AppError.create({ code: 'InvalidArgument', message: { key: 'k', fallback: 'f' } })),
    );
    expect(!bad.ok && bad.error.code).toBe('InvalidArgument');
    store.failNext('write', 'Io');
    const io = await slot.update(add('b'));
    expect(!io.ok && io.error.code).toBe('Io');
    expect(slot.value.items).toEqual(['a']);
  });

  it('rejects a result that violates the schema without writing', async () => {
    const { slot, store } = make();
    const r = await slot.update(() => ok({ schemaVersion: 1, items: [1 as unknown as string] }));
    expect(!r.ok && r.error.code).toBe('InvalidArgument');
    expect(store.writes).toEqual([]);
  });

  it('loads an existing document', async () => {
    const store = new InMemoryDocumentStore();
    store.simulateExternalChange('test/doc', { schemaVersion: 1, items: ['x'] });
    const { slot } = make(store);
    expect(await slot.load()).toEqual({ ok: true, value: true });
    expect(slot.value.items).toEqual(['x']);
  });

  it('re-applies the mutation on Stale after re-reading the winner', async () => {
    const store = new InMemoryDocumentStore();
    const { slot } = make(store);
    await slot.load();
    store.simulateExternalChange('test/doc', { schemaVersion: 1, items: ['other'] });
    const r = await slot.update(add('mine'));
    expect(r).toEqual({ ok: true, value: true });
    expect(slot.value.items).toEqual(['other', 'mine']);
  });

  it('gives up with Stale after repeated conflicts', async () => {
    const store = new InMemoryDocumentStore();
    const { slot } = make(store);
    await slot.load();
    const original = store.write.bind(store);
    store.write = async (name, doc, expected, o) => {
      store.simulateExternalChange(name, { schemaVersion: 1, items: [String(Math.random())] });
      return original(name, doc, expected, o);
    };
    const r = await slot.update(add('x'));
    expect(!r.ok && r.error.code).toBe('Stale');
  });

  it('quarantines a corrupt document, reports ParseError and recovers on the next write', async () => {
    const store = new InMemoryDocumentStore();
    store.simulateExternalChange('test/doc', { schemaVersion: 1, items: 'nope' });
    const { slot, clock } = make(store);
    const r = await slot.load();
    expect(!r.ok && r.error.code).toBe('ParseError');
    expect(slot.value.items).toEqual([]);
    expect(store.version(`test/doc.corrupt-${String(clock.now())}`)).toBe(1);
    expect((await slot.update(add('fresh'))).ok).toBe(true);
    expect(slot.value.items).toEqual(['fresh']);
  });

  it('blocks writes for a document from a newer version and never overwrites it', async () => {
    const store = new InMemoryDocumentStore();
    store.simulateExternalChange('test/doc', { schemaVersion: 2, items: ['future'] });
    const { slot } = make(store);
    const r = await slot.load();
    expect(!r.ok && r.error.code).toBe('Unsupported');
    const w = await slot.update(add('x'));
    expect(!w.ok && w.error.code).toBe('Unsupported');
    expect(store.version('test/doc')).toBe(1);
  });

  it('blocks writes when the store cannot parse the document', async () => {
    const store = new InMemoryDocumentStore();
    store.seedRaw('test/doc', '{not json');
    const { slot } = make(store);
    const r = await slot.load();
    expect(!r.ok && r.error.code).toBe('ParseError');
    const w = await slot.update(add('x'));
    expect(!w.ok && w.error.code).toBe('ParseError');
  });

  it('unblocks once the stored document becomes valid again', async () => {
    const store = new InMemoryDocumentStore();
    store.seedRaw('test/doc', '{not json');
    const { slot } = make(store);
    await slot.load();
    store.simulateExternalChange('test/doc', { schemaVersion: 1, items: ['ok'] });
    expect((await slot.load()).ok).toBe(true);
    expect((await slot.update(add('more'))).ok).toBe(true);
  });

  it('propagates read errors', async () => {
    const { slot, store } = make();
    store.failNext('read', 'Io');
    const r = await slot.load();
    expect(!r.ok && r.error.code).toBe('Io');
  });

  it('is cancellable before writing', async () => {
    const { slot, store } = make();
    const c = new AbortController();
    c.abort();
    const r = await slot.update(add('x'), { signal: c.signal });
    expect(!r.ok && r.error.code).toBe('Cancelled');
    expect(store.writes).toEqual([]);
  });

  it('serialises concurrent updates', async () => {
    const { slot } = make();
    await Promise.all(Array.from({ length: 20 }, (_, i) => slot.update(add(String(i)))));
    expect(slot.value.items).toEqual(Array.from({ length: 20 }, (_, i) => String(i)));
  });

  it('notifies on external changes, with changed false for identical content', async () => {
    const store = new InMemoryDocumentStore();
    const { slot } = make(store);
    await slot.load();
    const seen: boolean[] = [];
    slot.watch((changed) => seen.push(changed));
    store.simulateExternalChange('test/doc', { schemaVersion: 1, items: ['a'] });
    await settle();
    store.simulateExternalChange('test/doc', { schemaVersion: 1, items: ['a'] });
    await settle();
    expect(seen).toEqual([true, false]);
  });

  it('does not report its own writes as changes... and stops after dispose', async () => {
    const store = new InMemoryDocumentStore();
    const { slot } = make(store);
    await slot.load();
    const seen: boolean[] = [];
    slot.watch((changed) => seen.push(changed));
    await slot.update(add('own'));
    await settle();
    expect(seen).toEqual([false]);
    slot.dispose();
    store.simulateExternalChange('test/doc', { schemaVersion: 1, items: ['z'] });
    await settle();
    expect(seen).toEqual([false]);
    slot.dispose();
  });

  it('reports a failed reload to the watcher', async () => {
    const store = new InMemoryDocumentStore();
    const { slot } = make(store);
    await slot.load();
    const seen: (string | undefined)[] = [];
    slot.watch((_c, e) => seen.push(e?.code));
    store.failNext('read', 'Io');
    store.simulateExternalChange('test/doc', { schemaVersion: 1, items: ['q'] });
    await settle();
    expect(seen).toEqual(['Io']);
  });
});
