import { afterEach, beforeEach, describe, expect, it } from 'vitest';

import { AppError, deferred } from '@git-averse/kernel';

import {
  RemoteWorld,
  codeOf,
  integrationPorts,
  servicesOf,
  value,
  worldHarness,
  type WorldHarness,
} from './__fixtures__/world.js';
import type { RemoteServices } from './remote-services.js';

let h: WorldHarness;
let s: RemoteServices;
let ports: ReturnType<typeof integrationPorts>;

beforeEach(async () => {
  h = await worldHarness(new RemoteWorld());
  ports = integrationPorts(h.world);
  s = servicesOf(h, { merge: ports.merge, rebase: ports.rebase });
});
afterEach(async () => {
  s.dispose();
  await h.dispose();
});

function advanceRemote(files: Record<string, string> = { 'r.txt': 'remote\n' }) {
  const r = h.world.remotes.get('origin');
  const tip = r?.refs.get('refs/heads/main');
  const c = h.world.commit(tip === undefined ? [] : [tip], { 'a.txt': 'a\n', ...files });
  r?.refs.set('refs/heads/main', c);
  return c;
}

function localCommit() {
  return h.world.local.commitFiles({ 'local.txt': 'local\n' }, 'local');
}

describe('PullService.pull', () => {
  it('is up to date when the upstream has nothing new', async () => {
    const base = h.world.tracked();
    const r = value(await s.pull.pull(h.session));
    expect(r.value).toMatchObject({
      status: 'upToDate',
      strategy: 'merge',
      before: base,
      after: base,
      fetched: [],
      conflicts: 0,
      branch: 'refs/heads/main',
      upstream: 'refs/remotes/origin/main',
    });
    expect(ports.calls).toEqual([]);
  });

  it('is up to date when the local branch is ahead', async () => {
    h.world.tracked();
    localCommit();
    expect(value(await s.pull.pull(h.session)).value.status).toBe('upToDate');
  });

  it('fast-forwards (reset --keep), and undo moves HEAD and the fetched refs back', async () => {
    const base = h.world.tracked();
    const next = advanceRemote();
    const r = value(await s.pull.pull(h.session));
    expect(r.value).toMatchObject({ status: 'fastForward', before: base, after: next });
    expect(r.value.fetched).toEqual([
      { ref: 'refs/remotes/origin/main', kind: 'updated', from: base, to: next },
    ]);
    expect(h.world.local.headOid()).toBe(next);
    expect(r.journalEntryId).toBeDefined();
    expect(ports.calls).toEqual([]);

    value(await h.undo());
    expect(h.world.local.headOid()).toBe(base);
    expect(h.world.local.refs.get('refs/remotes/origin/main')).toBe(base);

    value(await h.redo());
    expect(h.world.local.headOid()).toBe(next);
    expect(h.world.local.refs.get('refs/remotes/origin/main')).toBe(next);
  });

  it('forwards fetch progress as op.progress and op.output events', async () => {
    h.world.tracked();
    advanceRemote();
    value(await s.pull.pull(h.session));
    expect(
      h.events.some(([k, e]) => k === 'op.progress' && JSON.stringify(e).includes('Receiving')),
    ).toBe(true);
    expect(
      h.events.some(([k, e]) => k === 'op.output' && JSON.stringify(e).includes('remote: hello')),
    ).toBe(true);
  });

  it('ff-only refuses diverged histories (NonFastForward); the fetch stays, nothing journaled', async () => {
    h.world.tracked();
    const next = advanceRemote();
    localCommit();
    const r = await s.pull.pull(h.session, { mode: 'ff-only' });
    expect(codeOf(r)).toBe('NonFastForward');
    expect(!r.ok && r.error.details['reason']).toBe('diverged');
    expect(h.world.local.refs.get('refs/remotes/origin/main')).toBe(next);
    expect(value(await h.journal.load(h.session))).toEqual([]);
  });

  it('merges diverged histories through the merge port; undo resets back', async () => {
    const base = h.world.tracked();
    advanceRemote();
    const mine = localCommit();
    const r = value(await s.pull.pull(h.session));
    expect(r.value).toMatchObject({ status: 'merged', strategy: 'merge', before: mine });
    expect(ports.calls).toEqual([
      { kind: 'merge', opts: { source: 'refs/remotes/origin/main', ff: 'auto' } },
    ]);
    value(await h.undo());
    expect(h.world.local.headOid()).toBe(mine);
    expect(h.world.local.refs.get('refs/remotes/origin/main')).toBe(base);
  });

  it('pull.ff = false merges even when a fast-forward is possible', async () => {
    h.world.tracked();
    advanceRemote();
    h.world.setConfig('pull.ff', 'false');
    const r = value(await s.pull.pull(h.session));
    expect(r.value.status).toBe('merged');
    expect(ports.calls[0]?.opts).toMatchObject({ ff: 'no' });
  });

  it('rebases with autostash when pull.rebase = true (and --rebase-merges for merges)', async () => {
    h.world.tracked();
    advanceRemote();
    localCommit();
    h.world.setConfig('pull.rebase', 'true');
    expect(value(await s.pull.pull(h.session)).value).toMatchObject({
      status: 'rebased',
      strategy: 'rebase',
    });
    expect(ports.calls[0]).toEqual({
      kind: 'rebase',
      opts: { upstream: 'refs/remotes/origin/main', autostash: true },
    });
    value(await h.undo());
    h.world.setConfig('branch.main.rebase', 'merges');
    value(await s.pull.pull(h.session, { autostash: false }));
    expect(ports.calls[1]?.opts).toEqual({
      upstream: 'refs/remotes/origin/main',
      autostash: false,
      rebaseMerges: true,
    });
  });

  it('rebase mode fast-forwards without the rebase port when possible', async () => {
    h.world.tracked();
    const next = advanceRemote();
    const r = value(await s.pull.pull(h.session, { mode: 'rebase' }));
    expect(r.value.status).toBe('fastForward');
    expect(h.world.local.headOid()).toBe(next);
    expect(ports.calls).toEqual([]);
  });

  it('reports conflicts (operation stays in progress) and the autostash outcome', async () => {
    h.world.tracked();
    advanceRemote();
    const mine = localCommit();
    ports.script({ status: 'stopped', conflicts: [{}, {}], head: mine });
    const r = value(await s.pull.pull(h.session));
    expect(r.value).toMatchObject({ status: 'conflicts', conflicts: 2, after: mine });
    ports.script({ status: 'completed', head: mine, autostash: 'conflicted' });
    h.world.setConfig('pull.rebase', 'true');
    // The conflicted merge "was aborted" by the user: HEAD is back where it was.
    const r2 = value(await s.pull.pull(h.session));
    expect(r2.value).toMatchObject({ status: 'rebased', autostash: 'conflicted' });
  });

  it('maps fastForward and upToDate answers of the merge port', async () => {
    h.world.tracked();
    advanceRemote();
    localCommit();
    ports.script({ status: 'upToDate', head: null });
    expect(value(await s.pull.pull(h.session)).value.status).toBe('upToDate');
    ports.script({ status: 'fastForward', head: null });
    expect(value(await s.pull.pull(h.session)).value.status).toBe('fastForward');
  });

  it('returns the integration error', async () => {
    h.world.tracked();
    advanceRemote();
    localCommit();
    ports.script(AppError.create({ code: 'WouldOverwrite', message: { key: 'w', fallback: 'w' } }));
    expect(codeOf(await s.pull.pull(h.session))).toBe('WouldOverwrite');
    h.world.setConfig('pull.rebase', 'true');
    ports.script(
      AppError.create({ code: 'UnstagedChanges', message: { key: 'u', fallback: 'u' } }),
    );
    expect(codeOf(await s.pull.pull(h.session))).toBe('UnstagedChanges');
  });

  it('answers Unsupported for diverged histories when no merge or rebase port exists', async () => {
    const h2 = await worldHarness();
    const s2 = servicesOf(h2);
    try {
      h2.world.tracked();
      const r = h2.world.remotes.get('origin');
      const tip = r?.refs.get('refs/heads/main');
      r?.refs.set('refs/heads/main', h2.world.commit(tip === undefined ? [] : [tip]));
      h2.world.local.commitFiles({ 'l.txt': 'l\n' });
      const merged = await s2.pull.pull(h2.session);
      expect(codeOf(merged)).toBe('Unsupported');
      expect(!merged.ok && merged.error.details['kind']).toBe('merge');
      h2.world.setConfig('pull.rebase', 'true');
      const rebased = await s2.pull.pull(h2.session);
      expect(!rebased.ok && rebased.error.details['kind']).toBe('rebase');
    } finally {
      s2.dispose();
      await h2.dispose();
    }
  });

  it('pulls from a local upstream without fetching', async () => {
    const base = h.world.local.commitFiles({ 'a.txt': 'a\n' });
    const next = h.world.commit([base], { 'a.txt': 'b\n' });
    h.world.local.refs.set('refs/heads/dev', next);
    h.world.upstreams.set('refs/heads/main', { remote: '.', merge: 'refs/heads/dev' });
    const r = value(await s.pull.pull(h.session));
    expect(r.value).toMatchObject({
      status: 'fastForward',
      upstream: 'refs/heads/dev',
      fetched: [],
    });
    expect(h.world.calls.filter((c) => c.method === 'fetch')).toHaveLength(0);
  });

  it('refuses a detached HEAD, a branch without upstream and an unborn branch', async () => {
    expect(codeOf(await s.pull.pull(h.session))).toBe('PreconditionFailed'); // unborn
    const base = h.world.local.commitFiles({ 'a.txt': 'a\n' });
    const r = await s.pull.pull(h.session);
    expect(codeOf(r)).toBe('PreconditionFailed');
    expect(!r.ok && r.error.details['reason']).toBe('noUpstream');
    h.world.local.head = { kind: 'detached', oid: base };
    expect(codeOf(await s.pull.pull(h.session))).toBe('DetachedHead');
  });

  it('reports an upstream that vanished from the remote (NotFound, upstreamGone)', async () => {
    h.world.tracked();
    h.world.remotes.get('origin')?.refs.clear();
    h.world.setConfig('fetch.prune', 'true');
    const r = await s.pull.pull(h.session);
    expect(codeOf(r)).toBe('NotFound');
    expect(!r.ok && r.error.details['reason']).toBe('upstreamGone');
  });

  it('refuses invalid pull configuration (InvalidArgument)', async () => {
    h.world.tracked();
    h.world.setConfig('pull.ff', 'sometimes');
    expect(codeOf(await s.pull.pull(h.session))).toBe('InvalidArgument');
  });

  it('returns fetch and engine failures', async () => {
    h.world.tracked();
    h.world.failNext('fetch', 'AuthFailed');
    expect(codeOf(await s.pull.pull(h.session))).toBe('AuthFailed');
    h.world.failNext('config.get', 'Io');
    expect(codeOf(await s.pull.pull(h.session))).toBe('Io');
    advanceRemote();
    h.world.failNext('log.isAncestor', 'Io');
    expect(codeOf(await s.pull.pull(h.session))).toBe('Io');
    h.world.local.failNext('log.revParse', 'Io');
    expect(codeOf(await s.pull.pull(h.session))).toBe('Io');
  });

  it('is cancellable while fetching (kill class): Cancelled, nothing journaled', async () => {
    h.world.tracked();
    advanceRemote();
    const hold = deferred<undefined>();
    h.world.hold = hold.promise;
    const ac = new AbortController();
    const p = s.pull.pull(h.session, {}, { signal: ac.signal });
    await new Promise((r) => setTimeout(r, 5));
    ac.abort();
    expect(codeOf(await p)).toBe('Cancelled');
    expect(value(await h.journal.load(h.session))).toEqual([]);
  });

  it('undo refuses when HEAD moved since the pull (UndoConflict) and leaves everything', async () => {
    h.world.tracked();
    const next = advanceRemote();
    value(await s.pull.pull(h.session));
    const later = h.world.local.commitFiles({ 'later.txt': 'x\n' });
    expect(codeOf(await h.undo())).toBe('UndoConflict');
    expect(h.world.local.headOid()).toBe(later);
    expect(h.world.local.refs.get('refs/remotes/origin/main')).toBe(next);
  });

  it('undo puts HEAD back on the pulled commit when the fetched refs cannot be restored', async () => {
    h.world.tracked();
    const next = advanceRemote();
    value(await s.pull.pull(h.session));
    const elsewhere = h.world.commit([next]);
    h.world.local.refs.set('refs/remotes/origin/main', elsewhere);
    expect(codeOf(await h.undo())).toBe('UndoConflict');
    expect(h.world.local.headOid()).toBe(next);
  });

  it('undo of a conflicted pull (after the user aborted) restores only the fetched refs', async () => {
    const base = h.world.tracked();
    advanceRemote();
    const mine = localCommit();
    ports.script({ status: 'stopped', conflicts: [{}], head: mine });
    value(await s.pull.pull(h.session));
    value(await h.undo());
    expect(h.world.local.headOid()).toBe(mine);
    expect(h.world.local.refs.get('refs/remotes/origin/main')).toBe(base);
    value(await h.redo());
  });

  it('undo of a conflicted pull refuses once HEAD moved (the user concluded the merge)', async () => {
    h.world.tracked();
    advanceRemote();
    const mine = localCommit();
    ports.script({ status: 'stopped', conflicts: [{}], head: mine });
    value(await s.pull.pull(h.session));
    h.world.local.commitFiles({ 'resolved.txt': 'r\n' });
    expect(codeOf(await h.undo())).toBe('UndoConflict');
  });

  it('undo accepts a HEAD already back at the start (only the refs move)', async () => {
    const base = h.world.tracked();
    advanceRemote();
    value(await s.pull.pull(h.session));
    h.world.local.refs.set('refs/heads/main', base);
    value(await h.undo());
    expect(h.world.local.refs.get('refs/remotes/origin/main')).toBe(base);
  });

  it('redo refuses when HEAD is not where the pull started, and rolls back refs on reset failure', async () => {
    const base = h.world.tracked();
    const next = advanceRemote();
    value(await s.pull.pull(h.session));
    value(await h.undo());
    h.world.local.failNext('reset.reset', 'WouldOverwrite');
    expect(codeOf(await h.redo())).toBe('WouldOverwrite');
    expect(h.world.local.refs.get('refs/remotes/origin/main')).toBe(base);
    h.world.local.refs.set('refs/heads/main', h.world.commit([base]));
    expect(codeOf(await h.redo())).toBe('UndoConflict');
    expect(next).not.toBe(base);
  });

  it('undo reports a failing reset', async () => {
    h.world.tracked();
    advanceRemote();
    value(await s.pull.pull(h.session));
    h.world.local.failNext('reset.reset', 'WouldOverwrite');
    expect(codeOf(await h.undo())).toBe('WouldOverwrite');
  });

  it('the pull handler is a kill-cancellable, undoable network command', () => {
    expect(h.registry.list().find((d) => (d.type as string) === 'pull')).toEqual({
      type: 'pull',
      kind: 'network',
      undoable: true,
      cancellable: 'kill',
    });
  });
});
