import { afterEach, describe, expect, it } from 'vitest';

import { unsafeOid, unsafeRefName, unsafeRepoRelativePath } from '@git-averse/domain';

import { fakeRoot } from './__fixtures__/fake-git.js';
import { makeHarness, type Harness } from './__fixtures__/harness.js';
import { SnapshotStore, undoRefName } from './snapshot-store.js';

let h: Harness | undefined;
afterEach(async () => {
  await h?.dispose();
  h = undefined;
});

const main = unsafeRefName('refs/heads/main');
const feature = unsafeRefName('refs/heads/feature');

async function setup(): Promise<Harness> {
  h = await makeHarness({ samples: false });
  h.fake.commitFiles({ 'a.txt': 'a\n', 'dir/b.txt': 'b\n' });
  return h;
}

describe('SnapshotStore.take', () => {
  it('records HEAD and exactly the listed refs, missing ones as absent', async () => {
    const harness = await setup();
    const ctx = harness.context();
    const head = harness.fake.headOid();
    const snap = await harness.snapshots.take(ctx, {
      refs: [main, feature],
      index: false,
      backupPaths: false,
    });
    expect(snap.ok).toBe(true);
    if (!snap.ok) return;
    expect(snap.value).toMatchObject({
      head: { kind: 'branch', ref: 'refs/heads/main', oid: head },
      refsMode: 'list',
      indexCaptured: false,
      backupPaths: [],
      worktree: fakeRoot,
      at: harness.clock.now(),
      warnings: [],
    });
    expect(snap.value.indexTree).toBeUndefined();
    expect(snap.value.backup).toBeUndefined();
    expect(snap.value.id).toBe(
      harness.fake.objects.get(snap.value.commit)?.type === 'commit'
        ? (harness.fake.objects.get(snap.value.commit) as { tree: string }).tree
        : '',
    );
    const refs = await harness.snapshots.refsOf(ctx, snap.value);
    expect(refs).toEqual({
      ok: true,
      value: { mode: 'list', refs: { 'refs/heads/main': head, 'refs/heads/feature': null } },
    });
    expect(harness.fake.refs.get(undoRefName)).toBe(snap.value.commit);
    const commit = harness.fake.objects.get(snap.value.commit);
    expect(commit).toMatchObject({
      type: 'commit',
      parents: [head],
      message: 'git-averse snapshot\n\nprevious: none\n',
    });
    expect(harness.fake.calls).not.toContain('refUpdate.writeTree');
  });

  it("stores 'all' refs as one packed blob, never listing refs/git-averse", async () => {
    const harness = await setup();
    const head = harness.fake.headOid();
    if (head === undefined) throw new Error('no head');
    for (let i = 0; i < 300; i++)
      harness.fake.refs.set(`refs/tags/t-${String(i).padStart(3, '0')}`, head);
    const ctx = harness.context();
    const first = await harness.snapshots.take(ctx, {
      refs: 'all',
      index: false,
      backupPaths: false,
    });
    expect(first.ok).toBe(true);
    const before = harness.fake.calls.filter((c) => c === 'refUpdate.hashObject').length;
    const snap = await harness.snapshots.take(ctx, {
      refs: 'all',
      index: false,
      backupPaths: false,
    });
    if (!snap.ok) throw new Error('take failed');
    // One blob for the refs, one for the metadata, however many refs exist.
    expect(harness.fake.calls.filter((c) => c === 'refUpdate.hashObject').length - before).toBe(2);
    const refs = await harness.snapshots.refsOf(ctx, snap.value);
    if (!refs.ok) throw new Error('refs');
    expect(refs.value.mode).toBe('all');
    expect(Object.keys(refs.value.refs)).toHaveLength(301);
    expect(Object.keys(refs.value.refs).some((n) => n.startsWith('refs/git-averse/'))).toBe(false);
    // The chain links the second snapshot to the first.
    const commit = harness.fake.objects.get(snap.value.commit);
    expect(commit).toMatchObject({ parents: [first.ok ? first.value.commit : '', head] });
  });

  it('captures the index tree, or skips it with a warning when the index is unmerged', async () => {
    const harness = await setup();
    const ctx = harness.context();
    const ok1 = await harness.snapshots.take(ctx, { refs: [], index: true, backupPaths: false });
    if (!ok1.ok) throw new Error('take');
    expect(ok1.value.indexCaptured).toBe(true);
    expect(ok1.value.indexTree).toBe(
      harness.fake.objects.get(harness.fake.headOid() ?? '')?.type === 'commit'
        ? (harness.fake.objects.get(harness.fake.headOid() ?? '') as { tree: string }).tree
        : '',
    );
    harness.fake.unmerged = true;
    const skipped = await harness.snapshots.take(ctx, {
      refs: [],
      index: true,
      backupPaths: false,
    });
    if (!skipped.ok) throw new Error('take');
    expect(skipped.value.indexCaptured).toBe(false);
    expect(skipped.value.indexTree).toBeUndefined();
    expect(skipped.value.warnings.map((w) => w.code)).toEqual(['undo.indexNotCaptured']);
    // Warnings survive a read back.
    const read = await harness.snapshots.read(ctx, skipped.value.id);
    expect(read.ok ? read.value.warnings : undefined).toEqual(skipped.value.warnings);
  });

  it('propagates a cancelled index capture', async () => {
    const harness = await setup();
    harness.fake.failNext('refUpdate.writeTree', 'Cancelled');
    const r = await harness.snapshots.take(harness.context(), {
      refs: [],
      index: true,
      backupPaths: false,
    });
    expect(r.ok ? undefined : r.error.code).toBe('Cancelled');
  });

  it('backs up only dirty discarded paths, and lists them', async () => {
    const harness = await setup();
    const ctx = harness.context();
    const clean = await harness.snapshots.take(ctx, {
      refs: [],
      index: true,
      backupPaths: [{ path: '.' }],
    });
    if (!clean.ok) throw new Error('take');
    expect(clean.value.backup).toBeUndefined();
    expect(clean.value.warnings).toEqual([]);
    harness.fake.fs.seed({
      [`${fakeRoot}/a.txt`]: 'changed\n',
      [`${fakeRoot}/new file ü.txt`]: 'n\n',
    });
    const dirty = await harness.snapshots.take(ctx, {
      refs: [],
      index: true,
      backupPaths: [{ path: '.' }],
    });
    if (!dirty.ok) throw new Error('take');
    expect(dirty.value.backup).toBeDefined();
    expect(dirty.value.backupPaths).toEqual(['a.txt', 'new file ü.txt']);
    expect(harness.fake.objects.get(dirty.value.commit)).toMatchObject({
      parents: [clean.value.commit, harness.fake.headOid(), dirty.value.backup],
    });
    const none = await harness.snapshots.take(ctx, { refs: [], index: false, backupPaths: [] });
    expect(none.ok && none.value.backup).toBeUndefined();
  });

  it('warns when some discarded files could not be backed up', async () => {
    const harness = await setup();
    harness.fake.fs.seed({ [`${fakeRoot}/a.txt`]: 'changed\n' });
    const ctx = harness.context();
    const status = ctx.engine.status.status.bind(ctx.engine.status);
    const lossyCtx = {
      ...ctx,
      engine: {
        ...ctx.engine,
        status: {
          status: async (...a: Parameters<typeof status>) => {
            const st = await status(...a);
            if (!st.ok) return st;
            const first = st.value.entries[0];
            if (first === undefined) return st;
            const entries = [...st.value.entries, { ...first, pathLossy: true }];
            return { ok: true as const, value: { ...st.value, entries } };
          },
        },
      },
    };
    const r = await harness.snapshots.take(lossyCtx, {
      refs: [],
      index: false,
      backupPaths: [{ path: '.' }],
    });
    if (!r.ok) throw new Error('take');
    expect(r.value.backupPaths).toEqual(['a.txt']);
    expect(r.value.warnings).toEqual([
      expect.objectContaining({ code: 'undo.backupPartial', details: { skipped: 1 } }) as unknown,
    ]);
  });

  it('warns instead of backing up above the size cap, or without a strategy', async () => {
    h = await makeHarness({ samples: false, maxBackupBytes: 10 });
    h.fake.commitFiles({ 'a.txt': 'a\n' });
    h.fake.fs.seed({ [`${fakeRoot}/a.txt`]: 'this is longer than ten bytes\n' });
    const big = await h.snapshots.take(h.context(), {
      refs: [],
      index: false,
      backupPaths: [{ path: 'a.txt' }],
    });
    if (!big.ok) throw new Error('take');
    expect(big.value.backup).toBeUndefined();
    expect(big.value.warnings).toEqual([
      expect.objectContaining({
        code: 'undo.backupTooLarge',
        details: { bytes: 30, maxBytes: 10 },
      }),
    ]);
    const bare = new SnapshotStore(h.clock);
    const none = await bare.take(h.context(), {
      refs: [],
      index: false,
      backupPaths: [{ path: 'a.txt' }],
    });
    expect(none.ok ? none.value.warnings.map((w) => w.code) : undefined).toEqual([
      'undo.backupUnavailable',
    ]);
  });

  it('propagates backup failures', async () => {
    const harness = await setup();
    harness.fake.fs.seed({ [`${fakeRoot}/a.txt`]: 'changed\n' });
    harness.fake.failNext('status.status', 'Io');
    const r = await harness.snapshots.take(harness.context(), {
      refs: [],
      index: false,
      backupPaths: [{ path: '.' }],
    });
    expect(r.ok ? undefined : r.error.code).toBe('Io');
  });

  it('propagates head, refs and object failures', async () => {
    const harness = await setup();
    const ctx = harness.context();
    const spec = { refs: [main], index: false, backupPaths: false } as const;
    for (const method of [
      'discovery.head',
      'refs.list',
      'refUpdate.hashObject',
      'refUpdate.mktree',
      'refUpdate.commitTree',
      'log.revParse',
    ]) {
      harness.fake.failNext(method, 'Io');
      const r = await harness.snapshots.take(ctx, spec);
      expect(r.ok ? undefined : r.error.code, method).toBe('Io');
    }
    // The metadata blob is the second hashObject call.
    let n = 0;
    const original = ctx.engine.refUpdate.hashObject.bind(ctx.engine.refUpdate);
    const flaky = {
      ...ctx,
      engine: {
        ...ctx.engine,
        refUpdate: {
          ...ctx.engine.refUpdate,
          hashObject: (...a: Parameters<typeof original>) => {
            n++;
            return n === 2
              ? Promise.resolve({ ok: false as const, error: { code: 'Io' } as never })
              : original(...a);
          },
        },
      },
    };
    const r = await harness.snapshots.take(flaky, spec);
    expect(r.ok).toBe(false);
  });

  it('retries when another writer moved the chain, and gives up after three attempts', async () => {
    const harness = await setup();
    const ctx = harness.context();
    harness.fake.failNext('refUpdate.update', 'PreconditionFailed');
    const r = await harness.snapshots.take(ctx, { refs: [], index: false, backupPaths: false });
    expect(r.ok).toBe(true);
    for (let i = 0; i < 3; i++) harness.fake.failNext('refUpdate.update', 'PreconditionFailed');
    const gave = await harness.snapshots.take(ctx, { refs: [], index: false, backupPaths: false });
    expect(gave.ok ? undefined : gave.error.code).toBe('PreconditionFailed');
    harness.fake.failNext('refUpdate.update', 'Io');
    const io = await harness.snapshots.take(ctx, { refs: [], index: false, backupPaths: false });
    expect(io.ok ? undefined : io.error.code).toBe('Io');
  });

  it('honours an aborted call signal', async () => {
    const harness = await setup();
    harness.fake.fs.seed({ [`${fakeRoot}/a.txt`]: 'changed\n' });
    const ac = new AbortController();
    ac.abort();
    const r = await harness.snapshots.take(
      harness.context(),
      { refs: [], index: false, backupPaths: [{ path: '.' }] },
      { signal: ac.signal },
    );
    expect(r.ok ? undefined : r.error.code).toBe('Cancelled');
  });
});

describe('SnapshotStore.read and list', () => {
  it('finds snapshots by id, newest first, with or without a hint', async () => {
    const harness = await setup();
    const ctx = harness.context();
    const ids: string[] = [];
    const commits: string[] = [];
    for (let i = 0; i < 4; i++) {
      await harness.clock.advance(1000);
      const s = await harness.snapshots.take(ctx, {
        refs: [main],
        index: true,
        backupPaths: false,
      });
      if (!s.ok) throw new Error('take');
      ids.push(s.value.id);
      commits.push(s.value.commit);
    }
    expect(new Set(ids).size).toBe(4);
    const listed = await harness.snapshots.list(ctx);
    expect(listed.ok ? listed.value.map((s) => s.id) : undefined).toEqual([...ids].reverse());
    const oldest = await harness.snapshots.read(ctx, ids[0] ?? '');
    expect(oldest.ok ? oldest.value.commit : undefined).toBe(commits[0]);
    const before = harness.fake.calls.filter((c) => c === 'log.commit').length;
    const hinted = await harness.snapshots.read(ctx, ids[0] ?? '', { hint: commits[0] ?? '' });
    expect(hinted.ok ? hinted.value.id : undefined).toBe(ids[0]);
    expect(harness.fake.calls.filter((c) => c === 'log.commit').length - before).toBe(1);
    // A stale or bogus hint falls back to the walk.
    const stale = await harness.snapshots.read(ctx, ids[0] ?? '', { hint: commits[3] ?? '' });
    expect(stale.ok ? stale.value.id : undefined).toBe(ids[0]);
    const bogus = await harness.snapshots.read(ctx, ids[1] ?? '', { hint: 'not-an-oid' });
    expect(bogus.ok ? bogus.value.id : undefined).toBe(ids[1]);
    const missingHint = await harness.snapshots.read(ctx, ids[1] ?? '', { hint: 'f'.repeat(40) });
    expect(missingHint.ok ? missingHint.value.id : undefined).toBe(ids[1]);
    const missing = await harness.snapshots.read(ctx, 'nope');
    expect(missing.ok ? undefined : missing.error.code).toBe('NotFound');
  });

  it('returns an empty list and NotFound without a chain', async () => {
    const harness = await setup();
    const ctx = harness.context();
    expect(await harness.snapshots.list(ctx)).toEqual({ ok: true, value: [] });
    const r = await harness.snapshots.read(ctx, 'x');
    expect(r.ok ? undefined : r.error.code).toBe('NotFound');
  });

  it('reports a damaged chain and unreadable metadata as ParseError', async () => {
    const harness = await setup();
    const ctx = harness.context();
    const head = harness.fake.headOid();
    if (head === undefined) throw new Error('no head');
    harness.fake.refs.set(undoRefName, head);
    const broken = await harness.snapshots.list(ctx);
    expect(broken.ok ? undefined : broken.error.code).toBe('ParseError');

    const fake = harness.fake;
    const badMeta = fake.putBlob('{not json');
    const refsBlob = fake.putBlob('# git-averse refs v1 list\n');
    const tree = fake.putTree([
      { path: unsafeRepoRelativePath('meta.json'), mode: '100644', type: 'blob', oid: badMeta },
      { path: unsafeRepoRelativePath('refs'), mode: '100644', type: 'blob', oid: refsBlob },
    ]);
    fake.refs.set(undoRefName, fake.putCommit(tree, [], 'git-averse snapshot\n\nprevious: none\n'));
    const json = await harness.snapshots.list(ctx);
    expect(json.ok ? undefined : json.error).toMatchObject({
      code: 'ParseError',
      message: { key: 'commands.snapshot.meta' },
    });

    const wrongMeta = fake.putBlob('{"v":7}');
    const tree2 = fake.putTree([
      { path: unsafeRepoRelativePath('meta.json'), mode: '100644', type: 'blob', oid: wrongMeta },
      { path: unsafeRepoRelativePath('refs'), mode: '100644', type: 'blob', oid: refsBlob },
    ]);
    fake.refs.set(
      undoRefName,
      fake.putCommit(tree2, [], 'git-averse snapshot\n\nprevious: none\n'),
    );
    const schema = await harness.snapshots.list(ctx);
    expect(schema.ok ? undefined : schema.error.code).toBe('ParseError');

    // A previous-link that does not match the first parent is not a snapshot commit.
    const goodMeta = fake.putBlob(
      JSON.stringify({
        v: 1,
        worktree: '/repo',
        head: { kind: 'unborn', ref: 'refs/heads/main' },
        at: 1,
        refsMode: 'list',
        indexCaptured: false,
        backupPaths: [],
        warnings: [],
      }),
    );
    const tree3 = fake.putTree([
      { path: unsafeRepoRelativePath('meta.json'), mode: '100644', type: 'blob', oid: goodMeta },
    ]);
    fake.refs.set(
      undoRefName,
      fake.putCommit(tree3, [head], `git-averse snapshot\n\nprevious: ${'1'.repeat(40)}\n`),
    );
    const mismatch = await harness.snapshots.list(ctx);
    expect(mismatch.ok ? undefined : mismatch.error.code).toBe('ParseError');
    // Without a refs entry the snapshot cannot be loaded.
    fake.refs.set(
      undoRefName,
      fake.putCommit(tree3, [], 'git-averse snapshot\n\nprevious: none\n'),
    );
    const noRefs = await harness.snapshots.list(ctx);
    expect(noRefs.ok ? undefined : noRefs.error.code).toBe('ParseError');
    // Bad oids in the metadata.
    for (const meta of [
      { head: { kind: 'detached', oid: 'zz' } },
      { head: { kind: 'branch', ref: 'bad ref' } },
      { head: { kind: 'unborn' }, indexTree: 'x' },
      { head: { kind: 'unborn' }, backup: 'y' },
    ]) {
      const m = fake.putBlob(
        JSON.stringify({
          v: 1,
          worktree: '/repo',
          at: 1,
          refsMode: 'list',
          indexCaptured: false,
          backupPaths: [],
          warnings: [],
          ...meta,
        }),
      );
      const t = fake.putTree([
        { path: unsafeRepoRelativePath('meta.json'), mode: '100644', type: 'blob', oid: m },
        { path: unsafeRepoRelativePath('refs'), mode: '100644', type: 'blob', oid: refsBlob },
      ]);
      fake.refs.set(undoRefName, fake.putCommit(t, [], 'git-averse snapshot\n\nprevious: none\n'));
      const r = await harness.snapshots.list(ctx);
      expect(r.ok, JSON.stringify(meta)).toBe(false);
    }
    // A subject that is not ours.
    fake.refs.set(undoRefName, fake.putCommit(tree3, [], 'something else\n\nprevious: none\n'));
    expect((await harness.snapshots.list(ctx)).ok).toBe(false);
    fake.refs.set(
      undoRefName,
      fake.putCommit(tree3, [], 'git-averse snapshot\n\nprevious: nothex\n'),
    );
    expect((await harness.snapshots.list(ctx)).ok).toBe(false);
    fake.refs.set(undoRefName, fake.putCommit(tree3, [], 'git-averse snapshot\n\nno link\n'));
    expect((await harness.snapshots.list(ctx)).ok).toBe(false);
  });

  it('propagates a failing tip read and cancels a walk', async () => {
    const harness = await setup();
    const ctx = harness.context();
    await harness.snapshots.take(ctx, { refs: [], index: false, backupPaths: false });
    harness.fake.failNext('log.revParse', 'Io');
    const r = await harness.snapshots.list(ctx);
    expect(r.ok ? undefined : r.error.code).toBe('Io');
    harness.fake.failNext('log.commit', 'Io');
    const c = await harness.snapshots.list(ctx);
    expect(c.ok ? undefined : c.error.code).toBe('Io');
    harness.fake.failNext('blob.read', 'Io');
    const b = await harness.snapshots.list(ctx);
    expect(b.ok ? undefined : b.error.code).toBe('Io');
    const ac = new AbortController();
    ac.abort();
    const aborted = await harness.snapshots.list(ctx, { signal: ac.signal });
    expect(aborted.ok ? undefined : aborted.error.code).toBe('Cancelled');
    harness.fake.failNext('log.commit', 'Cancelled');
    const s = await harness.snapshots.list(ctx);
    const first = s.ok ? undefined : s.error.code;
    expect(first).toBe('Cancelled');
    const snaps = await harness.snapshots.list(ctx);
    const id = snaps.ok ? snaps.value[0]?.commit : undefined;
    harness.fake.failNext('log.commit', 'Cancelled');
    const hinted = await harness.snapshots.read(ctx, 'whatever', { hint: id ?? '' });
    expect(hinted.ok ? undefined : hinted.error.code).toBe('Cancelled');
    harness.fake.failNext('blob.read', 'Io');
    const snap = snaps.ok ? snaps.value[0] : undefined;
    if (snap === undefined) throw new Error('no snapshot');
    const refs = await harness.snapshots.refsOf(ctx, snap);
    expect(refs.ok ? undefined : refs.error.code).toBe('Io');
    harness.fake.failNext('blob.lsTree', 'Io');
    const ls = await harness.snapshots.list(ctx);
    expect(ls.ok ? undefined : ls.error.code).toBe('Io');
  });

  it('stops walking after maxWalk snapshots', async () => {
    h = await makeHarness({ samples: false });
    const store = new SnapshotStore(h.clock, { maxWalk: 2 });
    const ctx = h.context();
    for (let i = 0; i < 3; i++) {
      await h.clock.advance(1);
      await store.take(ctx, { refs: [], index: false, backupPaths: false });
    }
    const listed = await store.list(ctx);
    expect(listed.ok ? listed.value.length : undefined).toBe(2);
  });
});

describe('SnapshotStore.prune', () => {
  async function chain(harness: Harness, n: number): Promise<string[]> {
    const ids: string[] = [];
    for (let i = 0; i < n; i++) {
      await harness.clock.advance(86_400_000);
      const s = await harness.snapshots.take(harness.context(), {
        refs: [main],
        index: true,
        backupPaths: false,
      });
      if (!s.ok) throw new Error('take');
      ids.push(s.value.id);
    }
    return ids;
  }

  it('keeps the newest N, rewriting the chain with stable ids', async () => {
    const harness = await setup();
    const ctx = harness.context();
    const ids = await chain(harness, 5);
    const oldTip = harness.fake.refs.get(undoRefName);
    expect(await harness.snapshots.prune(ctx, { count: 2, days: 365 })).toEqual({
      ok: true,
      value: undefined,
    });
    const listed = await harness.snapshots.list(ctx);
    expect(listed.ok ? listed.value.map((s) => s.id) : undefined).toEqual([ids[4], ids[3]]);
    expect(harness.fake.refs.get(undoRefName)).not.toBe(oldTip);
    const oldest = await harness.snapshots.read(ctx, ids[0] ?? '');
    expect(oldest.ok ? undefined : oldest.error.code).toBe('NotFound');
    // The kept snapshots still point at their HEAD commits.
    const kept = listed.ok ? listed.value : [];
    for (const s of kept) {
      expect(harness.fake.objects.get(s.commit)).toMatchObject({ type: 'commit' });
      const commit = harness.fake.objects.get(s.commit) as unknown as { parents: string[] };
      expect(commit.parents).toContain(harness.fake.headOid());
    }
  });

  it('drops snapshots older than the age limit, and is a no-op when everything is kept', async () => {
    const harness = await setup();
    const ctx = harness.context();
    const ids = await chain(harness, 4);
    const tip = harness.fake.refs.get(undoRefName);
    expect((await harness.snapshots.prune(ctx, { count: 10, days: 10 })).ok).toBe(true);
    expect(harness.fake.refs.get(undoRefName)).toBe(tip);
    expect((await harness.snapshots.prune(ctx, { count: 10, days: 1.5 })).ok).toBe(true);
    const listed = await harness.snapshots.list(ctx);
    expect(listed.ok ? listed.value.map((s) => s.id) : undefined).toEqual([ids[3], ids[2]]);
  });

  it('deletes the chain ref when nothing is kept, and does nothing without a chain', async () => {
    const harness = await setup();
    const ctx = harness.context();
    expect((await harness.snapshots.prune(ctx, { count: 0, days: 1 })).ok).toBe(true);
    await chain(harness, 2);
    expect((await harness.snapshots.prune(ctx, { count: 0, days: 100 })).ok).toBe(true);
    expect(harness.fake.refs.has(undoRefName)).toBe(false);
    expect(await harness.snapshots.list(ctx)).toEqual({ ok: true, value: [] });
  });

  it('refuses when the chain moved meanwhile and propagates failures', async () => {
    const harness = await setup();
    const ctx = harness.context();
    await chain(harness, 3);
    harness.fake.failNext('refUpdate.update', 'PreconditionFailed');
    const moved = await harness.snapshots.prune(ctx, { count: 1, days: 100 });
    expect(moved.ok ? undefined : moved.error.code).toBe('PreconditionFailed');
    harness.fake.failNext('refUpdate.commitTree', 'Io');
    const io = await harness.snapshots.prune(ctx, { count: 1, days: 100 });
    expect(io.ok ? undefined : io.error.code).toBe('Io');
    harness.fake.failNext('log.revParse', 'Io');
    const tip = await harness.snapshots.prune(ctx, { count: 1, days: 100 });
    expect(tip.ok ? undefined : tip.error.code).toBe('Io');
    harness.fake.failNext('blob.read', 'Io');
    const walk = await harness.snapshots.prune(ctx, { count: 1, days: 100 });
    expect(walk.ok ? undefined : walk.error.code).toBe('Io');
    const ac = new AbortController();
    const aborting = { ...ctx, signal: ac.signal };
    let commits = 0;
    const original = ctx.engine.refUpdate.commitTree.bind(ctx.engine.refUpdate);
    const r = await harness.snapshots.prune(
      {
        ...aborting,
        engine: {
          ...ctx.engine,
          refUpdate: {
            ...ctx.engine.refUpdate,
            commitTree: (...a: Parameters<typeof original>) => {
              commits++;
              ac.abort();
              return original(...a);
            },
          },
        },
      },
      { count: 2, days: 100 },
    );
    expect(r.ok ? undefined : r.error.code).toBe('Cancelled');
    expect(commits).toBe(1);
  });
});

describe('SnapshotStore ids', () => {
  it('derives the id from the snapshot tree', async () => {
    const harness = await setup();
    const s = await harness.snapshots.take(harness.context(), {
      refs: [],
      index: false,
      backupPaths: false,
    });
    if (!s.ok) throw new Error('take');
    const commit = harness.fake.objects.get(s.value.commit) as { tree: string };
    expect(s.value.id).toBe(commit.tree);
    expect(unsafeOid(s.value.id)).toBe(s.value.id);
  });
});
