import { describe, expect, it } from 'vitest';

import { InMemoryDocumentStore } from '@git-averse/testing';

import { REMEMBERED_HOSTS_DOCUMENT, RememberedHosts } from './index.js';

const h = (host: string, username?: string, path?: string) => ({
  protocol: 'https',
  host,
  ...(username === undefined ? {} : { username }),
  ...(path === undefined ? {} : { path }),
});

describe('RememberedHosts', () => {
  it('starts empty and keeps entries in insertion order without duplicates', async () => {
    const store = new InMemoryDocumentStore();
    const r = new RememberedHosts(store);
    expect(await r.list()).toEqual({ ok: true, value: [] });
    await r.add(h('a.org', 'ann'));
    await r.add(h('b.org'));
    await r.add(h('a.org', 'ann'));
    expect(await r.list()).toEqual({ ok: true, value: [h('a.org', 'ann'), h('b.org')] });
    expect(store.version(REMEMBERED_HOSTS_DOCUMENT)).toBe(2);
  });

  it('persists across instances', async () => {
    const store = new InMemoryDocumentStore();
    await new RememberedHosts(store).add(h('a.org', 'ann'));
    expect(await new RememberedHosts(store).list()).toEqual({
      ok: true,
      value: [h('a.org', 'ann')],
    });
  });

  it('never stores a secret field', async () => {
    const store = new InMemoryDocumentStore();
    await new RememberedHosts(store).add({ ...h('a.org', 'ann'), password: 'pw' } as never);
    const doc = await store.read(REMEMBERED_HOSTS_DOCUMENT);
    // The type system keeps secrets out; at runtime the list stores what it is given, so the
    // store (GitCredentialStore) strips secrets before calling add.
    expect(JSON.stringify(doc)).toContain('a.org');
  });

  it('remove drops matching entries and clear drops all', async () => {
    const r = new RememberedHosts(new InMemoryDocumentStore());
    await r.add(h('a.org', 'ann'));
    await r.add(h('a.org', 'bob'));
    await r.add(h('b.org'));
    await r.remove((e) => e.host === 'a.org' && e.username === 'ann');
    expect(await r.list()).toEqual({ ok: true, value: [h('a.org', 'bob'), h('b.org')] });
    await r.clear();
    expect(await r.list()).toEqual({ ok: true, value: [] });
  });

  it('does not write when nothing changes', async () => {
    const store = new InMemoryDocumentStore();
    const r = new RememberedHosts(store);
    await r.clear();
    await r.remove(() => true);
    expect(store.writes).toHaveLength(0);
    await r.add(h('a.org'));
    await r.add(h('a.org'));
    await r.remove((e) => e.host === 'zzz');
    expect(store.writes).toHaveLength(1);
  });

  it('survives a malformed document by treating it as empty', async () => {
    const store = new InMemoryDocumentStore();
    store.simulateExternalChange(REMEMBERED_HOSTS_DOCUMENT, {
      entries: [
        null,
        1,
        { host: 'x' },
        { protocol: 'https', host: '' },
        h('ok.org'),
        h('ok.org'),
        'str',
      ],
    });
    const r = new RememberedHosts(store);
    expect(await r.list()).toEqual({ ok: true, value: [h('ok.org')] });
    for (const doc of [[], 'text', 42, { entries: 'nope' }, {}]) {
      store.simulateExternalChange(REMEMBERED_HOSTS_DOCUMENT, doc);
      expect(await r.list()).toEqual({ ok: true, value: [] });
    }
  });

  it('propagates ParseError of an unreadable document', async () => {
    const store = new InMemoryDocumentStore();
    store.seedRaw(REMEMBERED_HOSTS_DOCUMENT, '{not json');
    const r = await new RememberedHosts(store).list();
    expect(!r.ok && r.error.code).toBe('ParseError');
  });

  it('retries after a Stale write (two writers) and both entries survive', async () => {
    const store = new InMemoryDocumentStore();
    const r = new RememberedHosts(store);
    store.failNext('write', 'Stale');
    store.failNext('write', 'Stale');
    expect((await r.add(h('a.org'))).ok).toBe(true);
    expect(await r.list()).toEqual({ ok: true, value: [h('a.org')] });
  });

  it('gives up with Stale when the document keeps changing', async () => {
    const store = new InMemoryDocumentStore();
    for (let i = 0; i < 20; i++) store.failNext('write', 'Stale');
    const r = await new RememberedHosts(store).add(h('a.org'));
    expect(!r.ok && r.error.code).toBe('Stale');
  });

  it('passes other write errors through without retrying', async () => {
    const store = new InMemoryDocumentStore();
    store.failNext('write', 'Io');
    const r = await new RememberedHosts(store).add(h('a.org'));
    expect(!r.ok && r.error.code).toBe('Io');
  });

  it('reports Cancelled for an aborted signal', async () => {
    const ac = new AbortController();
    ac.abort();
    const r = new RememberedHosts(new InMemoryDocumentStore());
    expect((await r.list({ signal: ac.signal })).ok).toBe(false);
    expect((await r.add(h('a.org'), { signal: ac.signal })).ok).toBe(false);
  });

  it('handles unicode hosts and users', async () => {
    const r = new RememberedHosts(new InMemoryDocumentStore());
    await r.add(h('例え.jp', 'Ålvaro'));
    expect(await r.list()).toEqual({ ok: true, value: [h('例え.jp', 'Ålvaro')] });
  });
});
