import { afterEach, describe, expect, it } from 'vitest';

import type { TestSession } from '@git-averse/application-testing';
import type { CommitQuery } from '@git-averse/ports';

import { changed, linear, sessionOf } from './__fixtures__/harness.js';
import { CommitSearchService } from './commit-search-service.js';

const sessions: TestSession[] = [];
afterEach(async () => {
  for (const s of sessions.splice(0)) await s.dispose();
});

async function open() {
  const b = linear(12);
  b.commit('needle', {
    files: { 'g.txt': 'the needle is here\n' },
    message: 'Fix: find the Needle\n\nbody',
  });
  const r = await sessionOf(b.build());
  sessions.push(r.s);
  return { ...r, b };
}

describe('CommitSearchService', () => {
  it('pages through matches with cursors, replacing any limit/skip of the query', async () => {
    const { s } = await open();
    const search = new CommitSearchService();
    const q: CommitQuery = { authors: ['a1@example.com'], limit: 1, skip: 100 };
    const seen: string[] = [];
    let cursor: string | undefined;
    do {
      const r = await search.search(s, q, cursor, 2);
      if (!r.ok) throw new Error(r.error.code);
      seen.push(...r.value.items.map((c) => c.subject));
      cursor = r.value.next;
    } while (cursor !== undefined);
    expect(seen).toEqual(['c10', 'c7', 'c4', 'c1']);
    const queries = s.recorded.calls.filter((c) => c.method === 'search').map((c) => c.args[1]);
    expect(queries.map((x) => [(x as CommitQuery).skip, (x as CommitQuery).limit])).toEqual([
      [0, 3],
      [2, 3],
    ]);
  });

  it('searches message text, content (-S), ids and paths', async () => {
    const { s, b } = await open();
    const search = new CommitSearchService();
    const text = await search.search(s, { text: 'Needle' });
    expect(text.ok && text.value.items.map((c) => c.subject)).toEqual(['Fix: find the Needle']);
    const pick = await search.search(s, { pickaxe: { text: 'needle' } });
    expect(pick.ok && pick.value.items.map((c) => c.oid)).toEqual([b.oid('needle')]);
    const sha = await search.search(s, { shaPrefix: b.oid('c3').slice(0, 8).toUpperCase() });
    expect(sha.ok && sha.value.items.map((c) => c.subject)).toEqual(['c3']);
    const path = await search.search(s, { paths: [{ path: 'g.txt' }] });
    expect(path.ok && path.value.items).toHaveLength(1);
    const none = await search.search(s, { text: 'no such thing' });
    expect(none).toEqual({ ok: true, value: { items: [] } });
  });

  it('a cursor from before a refs change is Stale', async () => {
    const { s } = await open();
    const search = new CommitSearchService();
    const first = await search.search(s, {}, undefined, 5);
    if (!first.ok || first.value.next === undefined) throw new Error('page');
    changed(s, ['refs']);
    expect(await search.search(s, {}, first.value.next, 5)).toMatchObject({
      ok: false,
      error: { code: 'Stale', retryable: true },
    });
  });

  it('validates the query, the cursor and the page size', async () => {
    const { s } = await open();
    const search = new CommitSearchService();
    const bad: CommitQuery[] = [
      { shaPrefix: 'xyz' },
      { shaPrefix: '' },
      { pickaxe: { text: '' } },
      { since: 10, until: 5 },
    ];
    for (const q of bad) {
      expect(await search.search(s, q)).toMatchObject({
        ok: false,
        error: { code: 'InvalidArgument' },
      });
    }
    for (const cursor of ['cs1.0-0', 'cs1.0-0.x', 'fh1.0-0.1', 'cs1.0-0.1.2']) {
      expect(await search.search(s, {}, cursor)).toMatchObject({
        ok: false,
        error: { code: 'InvalidArgument' },
      });
    }
    expect(await search.search(s, {}, undefined, 0)).toMatchObject({
      ok: false,
      error: { code: 'InvalidArgument' },
    });
  });

  it('propagates engine errors and cancellation', async () => {
    const { s, model } = await open();
    const search = new CommitSearchService();
    model.failNext('log.search', 'GitFailed');
    expect(await search.search(s, {})).toMatchObject({ ok: false, error: { code: 'GitFailed' } });
    expect(await search.search(s, { text: '(', grepRegex: true })).toMatchObject({ ok: false });
    const c = new AbortController();
    c.abort();
    expect(await search.search(s, {}, undefined, 5, { signal: c.signal })).toMatchObject({
      ok: false,
      error: { code: 'Cancelled' },
    });
  });
});
