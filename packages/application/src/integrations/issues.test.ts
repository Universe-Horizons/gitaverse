import { describe, expect, it } from 'vitest';

import { AppError } from '@git-averse/kernel';

import { FakeRepo } from './__fixtures__/fake-repo.js';
import { codeOf, must } from './__fixtures__/fakes.js';
import { annToken, harness } from './__fixtures__/harness.js';
import { IssueService, checkNumber, resolveMe } from './issues.js';
import { RemoteMatcher } from './remote-matcher.js';
import { DefaultTrackerService } from './trackers.js';

const base = { host: 'fake.example', owner: 'acme', name: 'app' };

async function setup(o: { account?: boolean } = {}) {
  const h = harness();
  h.world.addRepo('acme', 'tracker');
  h.world.addIssue(base, {
    number: 10,
    title: 'Crash on start',
    labels: ['bug'],
    assignees: [{ login: 'ann' }],
  });
  h.world.addIssue(base, { number: 11, title: 'Dark mode', state: 'closed' });
  h.world.addIssue({ ...base, name: 'tracker' }, { number: 99, title: 'Elsewhere' });
  const repo = new FakeRepo().addRemote('origin', 'git@fake.example:acme/app.git');
  if (o.account !== false) must(await h.accounts.connect({ providerId: 'fake', token: annToken }));
  const matcher = new RemoteMatcher({
    registry: h.registry,
    accounts: h.accounts,
    remotes: repo.deps.remoteList,
  });
  const trackers = new DefaultTrackerService({ store: h.store });
  const issues = new IssueService({
    registry: h.registry,
    matcher,
    accounts: h.accounts,
    trackers,
  });
  return { h, repo, trackers, issues, s: repo.session };
}

describe('IssueService (F-123)', () => {
  it('lists, filters and reads issues of the default tracker (primary remote)', async () => {
    const t = await setup();
    expect(must(await t.issues.list(t.s)).items.map((i) => i.number)).toEqual([10]);
    expect(must(await t.issues.list(t.s, { state: 'all' })).items.map((i) => i.number)).toEqual([
      10, 11,
    ]);
    expect(must(await t.issues.list(t.s, { assignee: '@me' })).items.map((i) => i.number)).toEqual([
      10,
    ]);
    expect(t.h.world.callsOf('issues.list').at(-1)?.args[1]).toEqual({ assignee: 'ann' });
    expect(must(await t.issues.list(t.s, { labels: ['bug'], search: 'Crash' })).items).toHaveLength(
      1,
    );
    expect(must(await t.issues.get(t.s, 11)).title).toBe('Dark mode');
    const tr = must(await t.issues.tracker(t.s));
    expect(tr?.repo).toEqual(base);
    expect(tr?.account?.login).toBe('ann');
  });

  it('creates and updates issues, validating titles and numbers first', async () => {
    const t = await setup();
    const created = must(
      await t.issues.create(t.s, { title: '  New  ', labels: ['x'], assignees: ['bob'] }),
    );
    expect(created).toMatchObject({
      title: 'New',
      body: '',
      labels: ['x'],
      assignees: [{ login: 'bob' }],
    });
    expect(must(await t.issues.create(t.s, { title: 'With body', body: 'b' })).body).toBe('b');
    const updated = must(
      await t.issues.update(t.s, created.number, { state: 'closed', title: 'Done' }),
    );
    expect(updated).toMatchObject({ state: 'closed', title: 'Done' });
    const calls = t.h.world.calls.length;
    expect(codeOf(await t.issues.create(t.s, { title: ' ' }))).toBe('InvalidArgument');
    expect(codeOf(await t.issues.create(t.s, { title: 'x'.repeat(2000) }))).toBe('InvalidArgument');
    expect(codeOf(await t.issues.update(t.s, 1, { title: '' }))).toBe('InvalidArgument');
    expect(codeOf(await t.issues.update(t.s, 0, {}))).toBe('InvalidArgument');
    expect(codeOf(await t.issues.get(t.s, -3))).toBe('InvalidArgument');
    expect(t.h.world.calls.length).toBe(calls);
    expect(codeOf(await t.issues.get(t.s, 12345))).toBe('NotFound');
  });

  it('another hosted repository as tracker; anonymous when no account matches', async () => {
    const t = await setup({ account: false });
    must(
      await t.trackers.set(
        { repoId: t.s.id },
        {
          kind: 'repository',
          providerId: 'fake',
          host: 'fake.example',
          owner: 'acme',
          name: 'tracker',
        },
      ),
    );
    expect(must(await t.issues.list(t.s)).items.map((i) => i.number)).toEqual([99]);
    expect(must(await t.issues.tracker(t.s))?.account).toBeNull();
    expect(codeOf(await t.issues.list(t.s, { author: '@me' }))).toBe('AuthFailed');
    expect(codeOf(await t.issues.create(t.s, { title: 'x' }))).toBe('AuthFailed');
  });

  it('a tracker on another repository with a matching account uses it', async () => {
    const t = await setup();
    must(
      await t.trackers.set('all', {
        kind: 'repository',
        providerId: 'fake',
        host: 'fake.example',
        owner: 'acme',
        name: 'tracker',
      }),
    );
    expect(must(await t.issues.tracker(t.s))?.account?.login).toBe('ann');
  });

  it('none: PreconditionFailed (noTracker) for every operation; unknown provider: NotFound', async () => {
    const t = await setup();
    must(await t.trackers.set({ repoId: t.s.id }, { kind: 'none' }));
    expect(must(await t.issues.tracker(t.s))).toBeNull();
    const r = await t.issues.list(t.s);
    expect(codeOf(r)).toBe('PreconditionFailed');
    expect(!r.ok && r.error.details['reason']).toBe('noTracker');
    expect(codeOf(await t.issues.get(t.s, 1))).toBe('PreconditionFailed');
    expect(codeOf(await t.issues.create(t.s, { title: 't' }))).toBe('PreconditionFailed');
    expect(codeOf(await t.issues.update(t.s, 1, {}))).toBe('PreconditionFailed');
    must(
      await t.trackers.set(
        { repoId: t.s.id },
        { kind: 'repository', providerId: 'gone', host: 'h', owner: 'o', name: 'n' },
      ),
    );
    expect(codeOf(await t.issues.tracker(t.s))).toBe('NotFound');
  });

  it('a named remote tracker; store and account errors pass through', async () => {
    const t = await setup();
    t.repo.addRemote('upstream', 'https://fake.example/acme/tracker.git');
    must(await t.trackers.set({ repoId: t.s.id }, { kind: 'remote', remote: 'upstream' }));
    expect(must(await t.issues.list(t.s)).items.map((i) => i.number)).toEqual([99]);
    t.h.store.failNext('read', 'Io');
    expect(codeOf(await t.issues.tracker(t.s))).toBe('Io');
    must(
      await t.trackers.set(
        { repoId: t.s.id },
        {
          kind: 'repository',
          providerId: 'fake',
          host: 'fake.example',
          owner: 'acme',
          name: 'tracker',
        },
      ),
    );
    const reads = ['read', 'read'] as const;
    t.h.store.failNext(reads[0], 'Io');
    expect(codeOf(await t.issues.list(t.s))).toBe('Io');
    // The second read is the account list.
    const orig = t.h.accounts.list.bind(t.h.accounts);
    t.h.accounts.list = () =>
      Promise.resolve({
        ok: false,
        error: AppError.create({ code: 'Io', message: { key: 'k', fallback: 'x' } }),
      });
    expect(codeOf(await t.issues.tracker(t.s))).toBe('Io');
    t.h.accounts.list = orig;
    const none = await setup();
    none.repo.remotes.splice(0);
    expect(codeOf(await none.issues.list(none.s))).toBe('NotFound');
  });

  it('helpers: resolveMe and checkNumber', () => {
    expect(resolveMe({ assignee: '@me', author: 'x' }, 'ann')).toEqual({
      ok: true,
      value: { assignee: 'ann', author: 'x' },
    });
    expect(resolveMe({ author: '@me' }, 'ann')).toEqual({ ok: true, value: { author: 'ann' } });
    expect(resolveMe({}, undefined)).toEqual({ ok: true, value: {} });
    expect(codeOf(resolveMe({ author: '@me' }, undefined))).toBe('AuthFailed');
    expect(checkNumber(5)).toEqual({ ok: true, value: 5 });
    expect(codeOf(checkNumber(Number.POSITIVE_INFINITY))).toBe('InvalidArgument');
  });
});
