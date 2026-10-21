import { afterEach, describe, expect, it } from 'vitest';

import type { TestSession } from '@git-averse/application-testing';
import { unsafeOid } from '@git-averse/domain';

import { branchy, changed, sessionOf } from './__fixtures__/harness.js';
import { PublishedStateService } from './published-state-service.js';

const sessions: TestSession[] = [];
afterEach(async () => {
  for (const s of sessions.splice(0)) await s.dispose();
});

async function open() {
  const b = branchy();
  const r = await sessionOf(b.build());
  sessions.push(r.s);
  return { ...r, b };
}

describe('PublishedStateService', () => {
  it('a commit contained in a remote-tracking branch is published', async () => {
    const { s, b } = await open();
    const published = new PublishedStateService();
    const r = await published.isPublished(s, [
      b.oid('m'),
      b.oid('a'),
      b.oid('b'),
      b.oid('f1'),
      b.oid('a'),
    ]);
    if (!r.ok) throw new Error(r.error.code);
    expect([...r.value]).toEqual([
      [b.oid('m'), false],
      [b.oid('a'), true],
      [b.oid('b'), true],
      [b.oid('f1'), false],
    ]);
    const calls = s.recorded.calls.filter((c) => c.method === 'containingRefs');
    expect(calls).toHaveLength(4);
    expect(calls.every((c) => c.args[2] === 'remote')).toBe(true);
  });

  it('caches answers per refs generation and keeps the input order', async () => {
    const { s, model, b } = await open();
    const published = new PublishedStateService();
    await published.isPublished(s, [b.oid('a')]);
    const r = await published.isPublished(s, [b.oid('f2'), b.oid('a')]);
    expect(r.ok && [...r.value.keys()]).toEqual([b.oid('f2'), b.oid('a')]);
    expect(model.callCount('log.containingRefs')).toBe(2);
    changed(s, ['refs']);
    await published.isPublished(s, [b.oid('a')]);
    expect(model.callCount('log.containingRefs')).toBe(3);
    expect(await published.isPublished(s, [])).toEqual({ ok: true, value: new Map() });
  });

  it('does not cache answers computed while refs moved', async () => {
    const { s, model, b } = await open();
    const original = model.log.containingRefs.bind(model.log);
    let race = true;
    (model.log as { containingRefs: typeof original }).containingRefs = async (...args) => {
      if (race) {
        race = false;
        s.generations.bump(['refs']);
      }
      return original(...args);
    };
    const published = new PublishedStateService();
    await published.isPublished(s, [b.oid('a')]);
    await published.isPublished(s, [b.oid('a')]);
    expect(model.callCount('log.containingRefs')).toBe(2);
  });

  it('propagates errors and cancellation', async () => {
    const { s, model, b } = await open();
    const published = new PublishedStateService();
    model.failNext('log.containingRefs', 'GitFailed');
    expect(await published.isPublished(s, [b.oid('a'), b.oid('b')])).toMatchObject({
      ok: false,
      error: { code: 'GitFailed' },
    });
    const c = new AbortController();
    c.abort();
    expect(await published.isPublished(s, [b.oid('a')], { signal: c.signal })).toMatchObject({
      ok: false,
      error: { code: 'Cancelled' },
    });
  });

  it('bounds its cache', async () => {
    const { s, model } = await open();
    let calls = 0;
    (model.log as { containingRefs: unknown }).containingRefs = () => {
      calls++;
      return Promise.resolve({ ok: true, value: [] });
    };
    const published = new PublishedStateService();
    const many = Array.from({ length: 10_001 }, (_, i) =>
      unsafeOid(i.toString(16).padStart(40, '0')),
    );
    const r = await published.isPublished(s, [...many, ...many.slice(0, 5)]);
    expect(r.ok && r.value.size).toBe(10_001);
    expect(calls).toBe(10_001);
    await published.isPublished(s, [unsafeOid('f'.repeat(40))]);
    // The cache was emptied to make room: an earlier answer is computed again.
    await published.isPublished(s, [many[0] ?? unsafeOid('0'.repeat(40))]);
    expect(calls).toBe(10_003);
  });
});
