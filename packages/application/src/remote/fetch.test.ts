import { afterEach, beforeEach, describe, expect, it } from 'vitest';

import { deferred, type Result } from '@git-averse/kernel';

import {
  FakeAskpass,
  RemoteWorld,
  codeOf,
  servicesOf,
  value,
  worldHarness,
  type WorldHarness,
} from './__fixtures__/world.js';
import type { ProgressEvent } from './ports.js';
import type { RemoteServices } from './remote-services.js';
import type { FetchOutcome } from './services.js';

let h: WorldHarness;
let s: RemoteServices;

beforeEach(async () => {
  h = await worldHarness(new RemoteWorld());
  s = servicesOf(h);
});
afterEach(async () => {
  s.dispose();
  await h.dispose();
});

/** Advances the remote's `main` by one commit and returns it. */
function advanceRemote(remote = 'origin', branch = 'main') {
  const r = h.world.remotes.get(remote);
  const tip = r?.refs.get(`refs/heads/${branch}`);
  const c = h.world.commit(tip === undefined ? [] : [tip], { 'r.txt': 'remote\n' });
  r?.refs.set(`refs/heads/${branch}`, c);
  return c;
}

describe('FetchService.fetch', () => {
  it('fetches every remote, journals the ref changes and undo moves them back', async () => {
    const base = h.world.tracked();
    const next = advanceRemote();
    h.world.remotes.get('origin')?.refs.set('refs/heads/feature', next);
    h.world.remotes.get('origin')?.refs.set('refs/tags/v1', base);
    const r = value(await s.fetch.fetch(h.session));
    expect(r.remotes).toBe('all');
    expect(r.updates).toEqual([
      { ref: 'refs/remotes/origin/feature', kind: 'created', from: null, to: next },
      { ref: 'refs/remotes/origin/main', kind: 'updated', from: base, to: next },
      { ref: 'refs/tags/v1', kind: 'created', from: null, to: base },
    ]);
    expect(r.journalEntryId).toBeDefined();
    expect(r.warnings).toEqual([]);
    expect(h.world.calls.find((c) => c.method === 'fetch')?.args[0]).toEqual({ remotes: 'all' });

    value(await h.undo());
    expect(h.world.local.refs.get('refs/remotes/origin/main')).toBe(base);
    expect(h.world.local.refs.has('refs/remotes/origin/feature')).toBe(false);
    expect(h.world.local.refs.has('refs/tags/v1')).toBe(false);

    value(await h.redo());
    expect(h.world.local.refs.get('refs/remotes/origin/main')).toBe(next);
    expect(h.world.local.refs.get('refs/tags/v1')).toBe(base);
  });

  it('undo of a pruning fetch recreates the deleted tracking ref', async () => {
    const base = h.world.tracked();
    h.world.local.refs.set('refs/remotes/origin/gone', base);
    const r = value(await s.fetch.fetch(h.session, { remotes: ['origin'], prune: true }));
    expect(r.updates).toEqual([
      { ref: 'refs/remotes/origin/gone', kind: 'deleted', from: base, to: null },
    ]);
    expect(h.world.calls.find((c) => c.method === 'fetch')?.args[0]).toEqual({
      remotes: ['origin'],
      prune: true,
    });
    value(await h.undo());
    expect(h.world.local.refs.get('refs/remotes/origin/gone')).toBe(base);
  });

  it('undo refuses (UndoConflict) and changes nothing when a fetched ref moved since', async () => {
    const base = h.world.tracked();
    const next = advanceRemote();
    h.world.remotes.get('origin')?.refs.set('refs/heads/other', next);
    value(await s.fetch.fetch(h.session));
    const moved = h.world.commit([next]);
    h.world.local.refs.set('refs/remotes/origin/main', moved);
    expect(codeOf(await h.undo())).toBe('UndoConflict');
    expect(h.world.local.refs.get('refs/remotes/origin/main')).toBe(moved);
    expect(h.world.local.refs.get('refs/remotes/origin/other')).toBe(next);
    expect(base).not.toBe(moved);
  });

  it('a failing ref update part-way rolls back the refs already moved', async () => {
    const base = h.world.tracked();
    const next = advanceRemote();
    h.world.remotes.get('origin')?.refs.set('refs/heads/zz', next);
    value(await s.fetch.fetch(h.session));
    // Undo moves origin/main back first, then deletes origin/zz: make the delete fail.
    h.world.local.failNext('refUpdate.delete', 'Io');
    expect(codeOf(await h.undo())).toBe('Io');
    expect(h.world.local.refs.get('refs/remotes/origin/main')).toBe(next);
    expect(h.world.local.refs.get('refs/remotes/origin/zz')).toBe(next);
    value(await h.undo());
    expect(h.world.local.refs.get('refs/remotes/origin/main')).toBe(base);
  });

  it('a ref that moved between the check and the update is an UndoConflict (rolled back)', async () => {
    h.world.tracked();
    advanceRemote();
    value(await s.fetch.fetch(h.session));
    h.world.local.failNext('refUpdate.update', 'PreconditionFailed');
    expect(codeOf(await h.undo())).toBe('UndoConflict');
  });

  it('does not journal a fetch that changed nothing', async () => {
    h.world.tracked();
    const r = value(await s.fetch.fetch(h.session));
    expect(r.updates).toEqual([]);
    expect(r.journalEntryId).toBeUndefined();
    expect(value(await h.journal.load(h.session))).toEqual([]);
  });

  it('record: false refreshes but leaves the undo history alone', async () => {
    h.world.tracked();
    advanceRemote();
    const r = value(await s.fetch.fetch(h.session, {}, { record: false }));
    expect(r.updates).toHaveLength(1);
    expect(r.journalEntryId).toBeUndefined();
    expect(value(await h.journal.load(h.session))).toEqual([]);
  });

  it('warns (fetch.notRecorded) when the refs moved again before recording', async () => {
    h.world.tracked();
    const next = advanceRemote();
    // Something moves the fetched ref while the journal step waits for the lock.
    const release = deferred<undefined>();
    const writing = h.session.lock.write(
      async () => {
        await release.promise;
        h.world.local.refs.set('refs/remotes/origin/main', h.world.commit([next]));
        return { ok: true, value: undefined };
      },
      { touches: ['refs'] },
    );
    const fetching = s.fetch.fetch(h.session);
    await new Promise((r) => setTimeout(r, 10));
    release.resolve(undefined);
    await writing;
    const r = value(await fetching);
    expect(r.updates).toHaveLength(1);
    expect(r.journalEntryId).toBeUndefined();
    expect(r.warnings.map((w) => w.code)).toEqual(['fetch.notRecorded']);
  });

  it('validates the request before touching the network', async () => {
    for (const req of [
      { remotes: [] },
      { remotes: ['bad name'] },
      { remotes: ['-x'] },
      { depth: 0 },
      { depth: 1.5 },
    ]) {
      expect(codeOf(await s.fetch.fetch(h.session, req))).toBe('InvalidArgument');
    }
    expect(h.world.calls).toHaveLength(0);
  });

  it('passes every option through', async () => {
    h.world.tracked();
    value(
      await s.fetch.fetch(h.session, {
        remotes: ['origin'],
        prune: false,
        pruneTags: true,
        tags: true,
        depth: 3,
        unshallow: false,
      }),
    );
    expect(h.world.calls[0]?.args[0]).toEqual({
      remotes: ['origin'],
      prune: false,
      pruneTags: true,
      tags: true,
      depth: 3,
      unshallow: false,
    });
  });

  it('returns network errors (nothing journaled)', async () => {
    h.world.failNext('fetch', 'AuthFailed');
    expect(codeOf(await s.fetch.fetch(h.session))).toBe('AuthFailed');
    expect(codeOf(await s.fetch.fetch(h.session, { remotes: ['nope'] }))).toBe('NotFound');
    expect(value(await h.journal.load(h.session))).toEqual([]);
  });

  it('forwards progress events', async () => {
    h.world.tracked();
    const seen: ProgressEvent[] = [];
    value(await s.fetch.fetch(h.session, {}, { onProgress: (e) => seen.push(e) }));
    expect(seen).toEqual(h.world.progress);
  });

  it('kills the transfer on cancellation (Cancelled)', async () => {
    h.world.tracked();
    const hold = deferred<undefined>();
    h.world.hold = hold.promise;
    const ac = new AbortController();
    const p = s.fetch.fetch(h.session, {}, { signal: ac.signal });
    await new Promise((r) => setTimeout(r, 5));
    ac.abort();
    expect(codeOf(await p)).toBe('Cancelled');
  });

  it('runs the transfer outside the write lock: reads proceed while it is in flight', async () => {
    h.world.tracked();
    advanceRemote();
    const hold = deferred<undefined>();
    h.world.hold = hold.promise;
    const p = s.fetch.fetch(h.session);
    await new Promise((r) => setTimeout(r, 5));
    expect(h.session.lock.state.writer).toBe(false);
    const read = await h.session.lock.worktreeRead(() =>
      Promise.resolve({ ok: true as const, value: 'diff' }),
    );
    expect(read).toEqual({ ok: true, value: 'diff' });
    const snap = await h.session.lock.snapshotRead(() =>
      Promise.resolve({ ok: true as const, value: 'graph' }),
    );
    expect(snap.ok).toBe(true);
    hold.resolve(undefined);
    expect(value(await p).updates).toHaveLength(1);
  });

  it('serialises fetches of one repository', async () => {
    h.world.tracked();
    const hold = deferred<undefined>();
    h.world.hold = hold.promise;
    const a = s.fetch.fetch(h.session);
    const b = s.fetch.fetch(h.session);
    await new Promise((r) => setTimeout(r, 5));
    expect(h.world.calls.filter((c) => c.method === 'fetch')).toHaveLength(1);
    h.world.hold = undefined;
    hold.resolve(undefined);
    const results: Result<FetchOutcome>[] = await Promise.all([a, b]);
    expect(results.every((r) => r.ok)).toBe(true);
    expect(h.world.calls.filter((c) => c.method === 'fetch')).toHaveLength(2);
  });

  it('goes through an askpass session bound to the credential flow', async () => {
    const askpass = new FakeAskpass();
    const h2 = await worldHarness();
    const s2 = servicesOf(h2, { askpass, credentialTimeoutMs: 1000 });
    try {
      h2.world.tracked();
      value(await s2.fetch.fetch(h2.session));
      const call = h2.world.calls.find((c) => c.method === 'fetch');
      expect(call?.options?.askpass?.env).toEqual({ GIT_ASKPASS: '/fake/askpass' });
      expect(askpass.released).toBe(1);
    } finally {
      s2.dispose();
      await h2.dispose();
    }
  });

  it('applies the per-command proxy settings', async () => {
    h.world.tracked();
    value(s.proxy.configure({ url: 'http://proxy.test:3128', caInfo: '/ca.pem' }));
    value(await s.fetch.fetch(h.session));
    expect(h.world.calls[0]?.options?.proxy).toEqual({
      url: 'http://proxy.test:3128',
      caInfo: '/ca.pem',
    });
  });

  it('the fetch command describes itself and is listed as a network command', () => {
    const d = h.registry.list().find((x) => (x.type as string) === 'fetch');
    expect(d).toEqual({
      type: 'fetch',
      kind: 'network',
      undoable: true,
      cancellable: 'queued-only',
    });
    const handler = h.registry.get('fetch');
    expect(handler?.describe({ remotes: 'all', updates: [] })).toMatchObject({
      key: 'remote.cmd.fetchAll',
    });
    expect(handler?.describe({ remotes: ['a', 'b'], updates: [] })).toMatchObject({
      params: { remotes: 'a, b' },
    });
  });

  it('the fetch record schema refuses malformed changes', async () => {
    const run = (params: unknown) => h.executor.run(h.session, { type: 'fetch', params } as never);
    const oid = 'a'.repeat(40);
    for (const params of [
      { remotes: 'all', updates: [] },
      { remotes: [], updates: [{ ref: 'refs/x', kind: 'created', from: null, to: oid }] },
      {
        remotes: 'all',
        updates: [{ ref: 'refs/git-averse/undo', kind: 'created', from: null, to: oid }],
      },
      { remotes: 'all', updates: [{ ref: 'refs/x', kind: 'created', from: oid, to: oid }] },
      { remotes: 'all', updates: [{ ref: 'refs/x', kind: 'updated', from: oid, to: oid }] },
      { remotes: 'all', updates: [{ ref: 'refs/x', kind: 'deleted', from: null, to: null }] },
      { remotes: 'all', updates: [{ ref: 'refs/x', kind: 'created', from: null, to: 'zz' }] },
      { remotes: 'all', updates: [{ ref: 'bad ref', kind: 'created', from: null, to: oid }] },
    ]) {
      expect(codeOf(await run(params))).toBe('InvalidArgument');
    }
  });
});
