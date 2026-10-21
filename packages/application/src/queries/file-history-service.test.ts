import { afterEach, describe, expect, it } from 'vitest';

import type { TestSession } from '@git-averse/application-testing';
import { unsafeRepoRelativePath } from '@git-averse/domain';
import { InMemoryReadModel, scenarioBuilder } from '@git-averse/testing';

import { linear, sessionOf } from './__fixtures__/harness.js';
import { FileHistoryService } from './file-history-service.js';

const sessions: TestSession[] = [];
afterEach(async () => {
  for (const s of sessions.splice(0)) await s.dispose();
});

async function open(data = linear(10).build()) {
  const r = await sessionOf(data);
  sessions.push(r.s);
  return r;
}

const f = unsafeRepoRelativePath('f.txt');

describe('FileHistoryService', () => {
  it('pages through a file history with cursors', async () => {
    const { s } = await open();
    const history = new FileHistoryService();
    const seen: string[] = [];
    let cursor: string | undefined;
    let pages = 0;
    do {
      const r = await history.page(s, f, cursor, 3);
      if (!r.ok) throw new Error(r.error.code);
      seen.push(...r.value.items.map((e) => e.commit.subject));
      cursor = r.value.next;
      pages++;
    } while (cursor !== undefined);
    expect(seen).toEqual(Array.from({ length: 10 }, (_, i) => `c${String(9 - i)}`));
    expect(pages).toBe(4);
    const all = await history.page(s, f);
    expect(all.ok && all.value.items).toHaveLength(10);
    expect(all.ok && all.value.next).toBeUndefined();
  });

  it('keeps the walk pinned to the first page’s HEAD', async () => {
    const before = linear(6).build();
    const model = new InMemoryReadModel(before);
    const { s } = await open(model as never);
    const history = new FileHistoryService();
    const first = await history.page(s, f, undefined, 2);
    if (!first.ok || first.value.next === undefined) throw new Error('page');
    model.mutate((d) => Object.assign(d, structuredClone(linear(9).build())));
    const second = await history.page(s, f, first.value.next, 2);
    expect(second.ok && second.value.items.map((e) => e.commit.subject)).toEqual(['c3', 'c2']);
  });

  it('follows renames', async () => {
    const b = scenarioBuilder({ path: '/repo' });
    b.commit('a', { files: { 'old name.txt': 'same content\n' } });
    b.commit('b', { files: { 'old name.txt': null, 'new name.txt': 'same content\n' } });
    b.commit('c', { files: { 'new name.txt': 'changed\n' } });
    const { s } = await open(b.build());
    const r = await new FileHistoryService().page(s, unsafeRepoRelativePath('new name.txt'));
    expect(
      r.ok && r.value.items.map((e) => [e.commit.subject, e.status, e.path, e.previousPath]),
    ).toEqual([
      ['c', 'M', 'new name.txt', undefined],
      ['b', 'R', 'new name.txt', 'old name.txt'],
      ['a', 'A', 'old name.txt', undefined],
    ]);
    expect(s.recorded.calls.find((c) => c.method === 'history')?.args[2]).toMatchObject({
      follow: true,
      limit: 101,
      skip: 0,
    });
  });

  it('an unborn HEAD has no history; bad cursors and sizes are rejected', async () => {
    const { s } = await open(scenarioBuilder({ path: '/repo' }).build());
    const history = new FileHistoryService();
    expect(await history.page(s, f)).toEqual({ ok: true, value: { items: [] } });
    for (const cursor of [
      '',
      'fh1',
      'fh1.zz.1',
      `fh1.${'a'.repeat(40)}.-1`,
      `xx.${'a'.repeat(40)}.1`,
      `fh1.${'a'.repeat(40)}.01`,
      `fh1.${'a'.repeat(40)}.1.2`,
      `fh1.${'g'.repeat(40)}.1`,
    ]) {
      expect(await history.page(s, f, cursor)).toMatchObject({
        ok: false,
        error: { code: 'InvalidArgument' },
      });
    }
    for (const size of [0, 1001, 2.5]) {
      expect(await history.page(s, f, undefined, size)).toMatchObject({
        ok: false,
        error: { code: 'InvalidArgument', message: { params: { max: 1000 } } },
      });
    }
  });

  it('propagates engine errors and cancellation', async () => {
    const { s, model } = await open();
    const history = new FileHistoryService();
    model.failNext('history.history', 'GitFailed');
    expect(await history.page(s, f)).toMatchObject({ ok: false, error: { code: 'GitFailed' } });
    model.failNext('discovery.head', 'NotARepository');
    expect(await history.page(s, f)).toMatchObject({
      ok: false,
      error: { code: 'NotARepository' },
    });
    const c = new AbortController();
    c.abort();
    expect(await history.page(s, f, undefined, 5, { signal: c.signal })).toMatchObject({
      ok: false,
      error: { code: 'Cancelled' },
    });
  });
});
