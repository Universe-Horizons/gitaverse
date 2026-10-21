import { afterEach, beforeEach, describe, expect, it } from 'vitest';

import { AppError, deferred } from '@git-averse/kernel';

import {
  RemoteWorld,
  codeOf,
  servicesOf,
  value,
  worldHarness,
  type WorldHarness,
} from './__fixtures__/world.js';
import { trackingRefOf, withLeaseSuggestion } from './handlers/index.js';
import type { PushOptions } from './ports.js';
import type { RemoteServices } from './remote-services.js';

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

function lastPush(): PushOptions | undefined {
  const calls = h.world.calls.filter((c) => c.method === 'push');
  return calls[calls.length - 1]?.args[0] as PushOptions | undefined;
}

describe('PushService.push', () => {
  it('pushes the current branch to its upstream (not undoable)', async () => {
    h.world.tracked();
    const mine = h.world.local.commitFiles({ 'b.txt': 'b\n' });
    const r = value(await s.push.push(h.session));
    expect(r.value).toMatchObject({
      remote: 'origin',
      branch: 'refs/heads/main',
      remoteBranch: 'refs/heads/main',
      forced: false,
      upstreamSet: false,
    });
    expect(r.value.updates[0]).toMatchObject({ status: 'fastForward' });
    expect(lastPush()).toEqual({ remote: 'origin', refspecs: ['refs/heads/main:refs/heads/main'] });
    expect(h.world.remotes.get('origin')?.refs.get('refs/heads/main')).toBe(mine);
    expect(r.journalEntryId).toBeUndefined();
    expect(value(await h.journal.load(h.session))).toEqual([]);
  });

  it('pushes to the upstream branch name from branch.<name>.merge', async () => {
    h.world.tracked();
    h.world.upstreams.set('refs/heads/main', { remote: 'origin', merge: 'refs/heads/trunk' });
    h.world.setConfig('branch.main.merge', 'refs/heads/trunk');
    value(await s.push.push(h.session, { followTags: true, noVerify: true }));
    expect(lastPush()).toEqual({
      remote: 'origin',
      refspecs: ['refs/heads/main:refs/heads/trunk'],
      followTags: true,
      noVerify: true,
    });
  });

  it('upstream prompt flow: no upstream → noUpstream with suggestions; then setUpstream', async () => {
    h.world.local.commitFiles({ 'a.txt': 'a\n' });
    const r = await s.push.push(h.session);
    expect(codeOf(r)).toBe('PreconditionFailed');
    expect(!r.ok && r.error.details).toMatchObject({
      reason: 'noUpstream',
      branch: 'main',
      suggestedRemote: 'origin',
      suggestedBranch: 'main',
      remotes: ['origin'],
    });
    expect(h.world.calls.filter((c) => c.method === 'push')).toHaveLength(0);

    const pushed = value(
      await s.push.push(h.session, { setUpstream: { remote: 'origin', branch: 'feature/x' } }),
    );
    expect(pushed.value).toMatchObject({ remoteBranch: 'refs/heads/feature/x', upstreamSet: true });
    expect(lastPush()).toMatchObject({
      setUpstream: true,
      refspecs: ['refs/heads/main:refs/heads/feature/x'],
    });
    expect(h.world.upstreams.get('refs/heads/main')).toEqual({
      remote: 'origin',
      merge: 'refs/heads/feature/x',
    });
  });

  it('setUpstream: true uses the default remote and the same branch name', async () => {
    h.world.local.commitFiles({ 'a.txt': 'a\n' });
    value(await s.push.push(h.session, { setUpstream: true }));
    expect(lastPush()).toMatchObject({
      remote: 'origin',
      refspecs: ['refs/heads/main:refs/heads/main'],
      setUpstream: true,
    });
  });

  it('chooses branch.<b>.pushRemote, then remote.pushDefault, then the only remote, then origin', async () => {
    h.world.local.commitFiles({ 'a.txt': 'a\n' });
    h.world.addRemote('fork');
    h.world.addRemote('mirror');
    expect(value(await s.push.resolve(h.session, { setUpstream: true })).remote).toBe('origin');
    h.world.setConfig('remote.pushDefault', 'mirror');
    expect(value(await s.push.resolve(h.session, { setUpstream: true })).remote).toBe('mirror');
    h.world.setConfig('branch.main.pushRemote', 'fork');
    expect(value(await s.push.resolve(h.session, { setUpstream: true })).remote).toBe('fork');
  });

  it('suggests nothing when several remotes exist and none is a default', async () => {
    h.world.remotes.clear();
    h.world.addRemote('a');
    h.world.addRemote('b');
    h.world.local.commitFiles({ 'a.txt': 'a\n' });
    const r = await s.push.push(h.session);
    expect(!r.ok && r.error.details).toMatchObject({ suggestedRemote: '', remotes: ['a', 'b'] });
    expect(codeOf(await s.push.push(h.session, { setUpstream: true }))).toBe('NotFound');
    h.world.remotes.clear();
    h.world.addRemote('solo');
    expect(value(await s.push.resolve(h.session, { setUpstream: true })).remote).toBe('solo');
  });

  it('refuses invalid setUpstream targets', async () => {
    h.world.local.commitFiles({ 'a.txt': 'a\n' });
    expect(
      codeOf(await s.push.push(h.session, { setUpstream: { remote: 'bad name', branch: 'x' } })),
    ).toBe('InvalidArgument');
    expect(
      codeOf(await s.push.push(h.session, { setUpstream: { remote: 'origin', branch: 'a..b' } })),
    ).toBe('InvalidArgument');
    expect(
      codeOf(await s.push.push(h.session, { setUpstream: { remote: 'nope', branch: 'x' } })),
    ).toBe('NotFound');
  });

  it('pushes another branch by name (drag-and-drop)', async () => {
    const base = h.world.tracked();
    h.world.local.refs.set('refs/heads/topic', base);
    h.world.upstreams.set('refs/heads/topic', { remote: 'origin', merge: 'refs/heads/topic' });
    value(await s.push.push(h.session, { branch: 'topic' }));
    expect(lastPush()?.refspecs).toEqual(['refs/heads/topic:refs/heads/topic']);
    expect(codeOf(await s.push.push(h.session, { branch: 'missing' }))).toBe('NotFound');
    expect(codeOf(await s.push.push(h.session, { branch: 'bad..name' }))).toBe('InvalidArgument');
  });

  it('maps a non-fast-forward rejection to the force-with-lease suggestion', async () => {
    const base = h.world.tracked();
    h.world.remotes.get('origin')?.refs.set('refs/heads/main', h.world.commit([base]));
    h.world.local.commitFiles({ 'mine.txt': 'm\n' });
    const r = await s.push.push(h.session);
    expect(codeOf(r)).toBe('NonFastForward');
    if (!r.ok) {
      expect(r.error.message.key).toBe('remote.push.nonFastForward');
      expect(r.error.details).toMatchObject({
        suggestion: 'forceWithLease',
        remote: 'origin',
        branch: 'refs/heads/main',
        remoteBranch: 'refs/heads/main',
        expect: base,
      });
    }
  });

  it('force pushes with an explicit lease on the tracking value, or the value the user saw', async () => {
    const base = h.world.tracked();
    const theirs = h.world.commit([base]);
    h.world.remotes.get('origin')?.refs.set('refs/heads/main', theirs);
    const mine = h.world.local.commitFiles({ 'mine.txt': 'm\n' });
    // The tracking ref still says `base`: the remote moved, so the lease fails.
    const stale = await s.push.push(h.session, { force: 'lease' });
    expect(codeOf(stale)).toBe('StaleInfo');
    expect(!stale.ok && stale.error.details['suggestion']).toBe('fetch');
    expect(lastPush()?.forceWithLease).toEqual([{ ref: 'refs/heads/main', expect: base }]);
    // After reviewing what is on the remote, the user forces with the value they saw.
    const r = value(await s.push.push(h.session, { force: 'lease', expect: theirs }));
    expect(r.value.forced).toBe(true);
    expect(h.world.remotes.get('origin')?.refs.get('refs/heads/main')).toBe(mine);
  });

  it('a lease with no tracking ref requires the remote branch to be absent', async () => {
    h.world.local.commitFiles({ 'a.txt': 'a\n' });
    value(
      await s.push.push(h.session, {
        force: 'lease',
        setUpstream: { remote: 'origin', branch: 'new' },
      }),
    );
    expect(lastPush()?.forceWithLease).toEqual([{ ref: 'refs/heads/new', expect: null }]);
    expect(codeOf(await s.push.push(h.session, { force: 'lease', expect: 'not-an-oid' }))).toBe(
      'InvalidArgument',
    );
  });

  it('passes other errors through unchanged', async () => {
    h.world.tracked();
    h.world.failNext('push', 'HookRejected');
    expect(codeOf(await s.push.push(h.session))).toBe('HookRejected');
    h.world.failNext('push', 'AuthFailed');
    expect(codeOf(await s.push.push(h.session))).toBe('AuthFailed');
  });

  it('refuses detached HEAD and unborn branches', async () => {
    expect(codeOf(await s.push.push(h.session))).toBe('PreconditionFailed');
    const c = h.world.local.commitFiles({ 'a.txt': 'a\n' });
    h.world.local.head = { kind: 'detached', oid: c };
    expect(codeOf(await s.push.push(h.session))).toBe('DetachedHead');
  });

  it('is cancellable while transferring (kill class)', async () => {
    h.world.tracked();
    const hold = deferred<undefined>();
    h.world.hold = hold.promise;
    const ac = new AbortController();
    const p = s.push.push(h.session, {}, { signal: ac.signal });
    await new Promise((r) => setTimeout(r, 5));
    ac.abort();
    expect(codeOf(await p)).toBe('Cancelled');
  });

  it('the push handler refuses a branch deleted before it ran', async () => {
    h.world.tracked();
    const params = value(await s.push.resolve(h.session, {}));
    h.world.local.refs.delete('refs/heads/main');
    const r = await h.executor.run(h.session, { type: 'push', params } as never);
    expect(codeOf(r)).toBe('NotFound');
  });
});

describe('PushService.pushTags / deleteRemoteRefs', () => {
  it('pushes all tags or selected tags', async () => {
    const base = h.world.tracked();
    h.world.local.refs.set('refs/tags/v1', base);
    const all = value(await s.push.pushTags(h.session, { tags: 'all' }));
    expect(all.value.updates.map((u) => u.dst)).toEqual(['refs/tags/v1']);
    expect(lastPush()).toEqual({ remote: 'origin', refspecs: [], tags: true });
    h.world.local.refs.set('refs/tags/v2', base);
    value(await s.push.pushTags(h.session, { remote: 'origin', tags: ['v1', 'refs/tags/v2'] }));
    expect(lastPush()?.refspecs).toEqual([
      'refs/tags/v1:refs/tags/v1',
      'refs/tags/v2:refs/tags/v2',
    ]);
  });

  it('refuses invalid tag pushes', async () => {
    expect(codeOf(await s.push.pushTags(h.session, { remote: 'bad name', tags: 'all' }))).toBe(
      'InvalidArgument',
    );
    expect(codeOf(await s.push.pushTags(h.session, { tags: [] }))).toBe('InvalidArgument');
    expect(codeOf(await s.push.pushTags(h.session, { tags: ['a..b'] }))).toBe('InvalidArgument');
    h.world.remotes.clear();
    expect(codeOf(await s.push.pushTags(h.session, { tags: 'all' }))).toBe('NotFound');
  });

  it('deletes remote branches and tags (and git drops the tracking ref)', async () => {
    const base = h.world.tracked();
    h.world.remotes.get('origin')?.refs.set('refs/heads/old', base);
    h.world.remotes.get('origin')?.refs.set('refs/tags/v0', base);
    h.world.local.refs.set('refs/remotes/origin/old', base);
    const r = value(
      await s.push.deleteRemoteRefs(h.session, {
        remote: 'origin',
        branches: ['old'],
        tags: ['v0'],
      }),
    );
    expect(r.value.updates.map((u) => u.status)).toEqual(['deleted', 'deleted']);
    expect(lastPush()).toEqual({
      remote: 'origin',
      refspecs: ['refs/heads/old', 'refs/tags/v0'],
      delete: true,
    });
    expect(h.world.local.refs.has('refs/remotes/origin/old')).toBe(false);
  });

  it('refuses an empty or invalid deletion', async () => {
    expect(codeOf(await s.push.deleteRemoteRefs(h.session, { remote: 'origin' }))).toBe(
      'InvalidArgument',
    );
    expect(
      codeOf(await s.push.deleteRemoteRefs(h.session, { remote: 'origin', branches: ['a b'] })),
    ).toBe('InvalidArgument');
    h.world.failNext('push', 'Io');
    expect(
      codeOf(await s.push.deleteRemoteRefs(h.session, { remote: 'origin', branches: ['x'] })),
    ).toBe('Io');
    h.world.failNext('push', 'Io');
    expect(codeOf(await s.push.pushTags(h.session, { tags: 'all' }))).toBe('Io');
  });

  it('describes the push commands', () => {
    const tags = h.registry.get('push.tags');
    expect(tags?.describe({ remote: 'o', tags: 'all' })).toMatchObject({
      key: 'remote.cmd.pushAllTags',
    });
    expect(tags?.describe({ remote: 'o', tags: ['refs/tags/a'] })).toMatchObject({
      params: { count: 1 },
    });
    const push = h.registry.get('push');
    expect(
      push?.describe({
        remote: 'o',
        branch: 'refs/heads/a',
        remoteBranch: 'refs/heads/a',
        force: 'lease',
      }),
    ).toMatchObject({ key: 'remote.cmd.forcePush' });
    expect(push?.touches({ setUpstream: true })).toEqual(['refs', 'config']);
    expect(
      h.registry.get('push.delete')?.describe({ remote: 'o', refs: ['refs/heads/a'] }),
    ).toMatchObject({
      params: { refs: 'refs/heads/a' },
    });
  });
});

describe('withLeaseSuggestion', () => {
  const p = {
    remote: 'o',
    branch: 'refs/heads/a',
    remoteBranch: 'refs/heads/a',
    force: false as const,
  };
  const make = (code: 'GitFailed' | 'NonFastForward' | 'StaleInfo', updates?: unknown) =>
    AppError.create({
      code,
      message: { key: 'k', fallback: 'f' },
      ...(updates === undefined ? {} : { details: { updates } }),
    });

  it('recognises per-ref rejections behind a generic error', () => {
    const e = withLeaseSuggestion(
      make('GitFailed', [
        { src: 'a', dst: 'b', status: 'rejected', summary: '', rejection: 'nonFastForward' },
      ]),
      p,
      null,
    );
    expect(e.code).toBe('NonFastForward');
    expect(e.details['expect']).toBe('');
  });

  it('leaves other errors alone, also when forcing', () => {
    const e = make('GitFailed', 'not-an-array');
    expect(withLeaseSuggestion(e, p, null)).toBe(e);
    const nonFf = make('NonFastForward');
    expect(withLeaseSuggestion(nonFf, { ...p, force: 'lease' }, null)).toBe(nonFf);
    expect(withLeaseSuggestion(make('GitFailed', [{ status: 'ok' }]), p, null).code).toBe(
      'GitFailed',
    );
  });

  it('tracking refs follow the remote branch name', () => {
    expect(trackingRefOf('origin', 'refs/heads/feature/x')).toBe('refs/remotes/origin/feature/x');
  });
});
