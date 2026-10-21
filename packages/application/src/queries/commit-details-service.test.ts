import { afterEach, describe, expect, it } from 'vitest';

import type { TestSession } from '@git-averse/application-testing';
import { unsafeOid } from '@git-averse/domain';

import { branchy, changed, sessionOf } from './__fixtures__/harness.js';
import { CommitDetailsService } from './commit-details-service.js';
import { DiffService } from './diff-service.js';
import { RefsService } from './refs-service.js';

const sessions: TestSession[] = [];
afterEach(async () => {
  for (const s of sessions.splice(0)) await s.dispose();
});

function scenario() {
  const b = branchy();
  b.commit('x', {
    files: { 'x.txt': 'x\n' },
    message:
      'Add x\n\nWhy x matters.\n\nCo-authored-by: Ada Lovelace <ada@example.com>\nco-authored-by: not an identity\nSigned-off-by: Bob <bob@example.com>',
  });
  return b;
}

async function open() {
  const b = scenario();
  const r = await sessionOf(b.build());
  sessions.push(r.s);
  return { ...r, b };
}

describe('CommitDetailsService', () => {
  it('returns the commit with parents, refs on it, files, trailers and co-authors', async () => {
    const { s, b } = await open();
    const details = new CommitDetailsService();
    const r = await details.get(s, b.oid('x'));
    if (!r.ok) throw new Error(r.error.code);
    const v = r.value;
    expect(v.commit.subject).toBe('Add x');
    expect(v.parents.map((p) => p.subject)).toEqual(["Merge 'feature'"]);
    expect(v.refs.map((x) => x.name)).toEqual(['refs/heads/main']);
    expect(v.files.files.map((f) => [f.path, f.status])).toEqual([['x.txt', 'A']]);
    expect(v.trailers.map((t) => t.token)).toEqual([
      'Co-authored-by',
      'co-authored-by',
      'Signed-off-by',
    ]);
    expect(v.coAuthors).toEqual([{ name: 'Ada Lovelace', email: 'ada@example.com' }]);
    expect(v.signature).toBeUndefined();
  });

  it('a merge lists both parents; a tag on a commit is among its refs', async () => {
    const { s, b } = await open();
    const details = new CommitDetailsService();
    const m = await details.get(s, b.oid('m'));
    expect(m.ok && m.value.parents.map((p) => p.oid)).toEqual([b.oid('b'), b.oid('f2')]);
    const a = await details.get(s, b.oid('a'));
    expect(a.ok && a.value.refs.map((x) => x.name)).toEqual(['refs/tags/v1']);
    expect(a.ok && a.value.parents).toEqual([]);
  });

  it('caches commits in the session details LRU and reuses shared services', async () => {
    const { s, model, b } = await open();
    const refs = new RefsService();
    const diffs = new DiffService();
    const details = new CommitDetailsService({ refs, diffs, diffOptions: {} });
    await details.get(s, b.oid('m'));
    const calls = model.callCount();
    await details.get(s, b.oid('m'));
    expect(model.callCount()).toBe(calls);
    // Parents loaded for `m` are reused when one of them is opened.
    await details.get(s, b.oid('f2'));
    expect(model.callCount('log.commit')).toBe(1);
    // Refs changes re-read refs but not the commit.
    changed(s, ['refs']);
    await details.get(s, b.oid('m'));
    expect(model.callCount('log.commit')).toBe(1);
    expect(model.callCount('refs.list')).toBe(2);
  });

  it('re-reads a parent evicted from a tiny cache', async () => {
    const { s, b } = await open();
    // Fill and churn the LRU so loaded parents get evicted before they are read back.
    for (let i = 0; i < 600; i++)
      s.caches.details.set(unsafeOid(i.toString(16).padStart(40, '0')), {} as never);
    const details = new CommitDetailsService();
    const original = s.caches.details.peek.bind(s.caches.details);
    let peeks = 0;
    s.caches.details.peek = (oid) => {
      // The second look at parent `b` (after the batch load) finds it evicted.
      if (oid === b.oid('b') && ++peeks === 2) s.caches.details.delete(oid);
      return original(oid);
    };
    const r = await details.get(s, b.oid('m'));
    expect(r.ok && r.value.parents.map((p) => p.subject)).toEqual(['b', 'f2']);
    expect(peeks).toBeGreaterThanOrEqual(2);
    expect(s.recorded.calls.filter((c) => c.method === 'commit')).toHaveLength(2);
  });

  it('propagates NotFound, engine errors and cancellation', async () => {
    const { s, model, b } = await open();
    const details = new CommitDetailsService();
    expect(await details.get(s, unsafeOid('e'.repeat(40)))).toMatchObject({
      ok: false,
      error: { code: 'NotFound' },
    });
    model.failNext('log.commits', 'GitFailed');
    expect(await details.get(s, b.oid('x'))).toMatchObject({
      ok: false,
      error: { code: 'GitFailed' },
    });
    model.failNext('diff.summary', 'Timeout');
    expect(await details.get(s, b.oid('f1'))).toMatchObject({
      ok: false,
      error: { code: 'Timeout' },
    });
    changed(s, ['refs']);
    model.failNext('refs.list', 'Io');
    expect(await details.get(s, b.oid('f1'))).toMatchObject({ ok: false, error: { code: 'Io' } });
    const c = new AbortController();
    c.abort();
    expect(await details.get(s, b.oid('a'), { signal: c.signal })).toMatchObject({
      ok: false,
      error: { code: 'Cancelled' },
    });
  });
});
