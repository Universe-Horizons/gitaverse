import { describe, expect, it } from 'vitest';

import { AppError, err, ok } from '@git-averse/kernel';
import { InMemoryFileSystem } from '@git-averse/testing';

import { FakeSessions, entry, errorCode, seedRepos, status, value } from './__fixtures__/fakes.js';
import {
  LaunchpadService,
  compareItems,
  matchesText,
  type LaunchpadItem,
} from './launchpad-service.js';
import type { Workspace } from './model.js';

const paths = ['/r/app', '/r/clone', '/r/lib', '/r/off', '/r/gone'];
const workspace: Workspace = {
  id: 'w',
  name: 'W',
  kind: 'manual',
  hidden: false,
  favourite: false,
  order: 0,
  excluded: [],
  createdAt: 0,
  repos: paths.map((p) => ({ id: p.slice(3), path: p, name: p.slice(3), favourite: false })),
};

const user = (login: string) => ({ login });
function pr(n: number, over: Record<string, unknown> = {}) {
  return {
    number: n,
    title: `PR ${String(n)}`,
    body: '',
    state: 'open',
    draft: false,
    author: user('ann'),
    webUrl: `https://h/app/pull/${String(n)}`,
    head: { ref: `feat-${String(n)}`, sha: 'a', repo: null, cloneUrl: null },
    base: { ref: 'main', sha: 'b', repo: null, cloneUrl: null },
    labels: [],
    assignees: [],
    reviewers: [],
    reviewState: 'none',
    mergeable: null,
    createdAt: 1,
    updatedAt: 100 + n,
    mergedAt: null,
    ...over,
  };
}
function issue(n: number, over: Record<string, unknown> = {}) {
  return {
    number: n,
    key: `#${String(n)}`,
    title: `Issue ${String(n)}`,
    body: '',
    state: 'open',
    author: user('bob'),
    webUrl: `https://h/app/issues/${String(n)}`,
    labels: ['bug'],
    assignees: [user('ann')],
    createdAt: 1,
    updatedAt: 200 + n,
    ...over,
  };
}
const e = (code: 'AuthFailed' | 'NotFound' | 'PreconditionFailed' | 'Io', reason?: string) =>
  AppError.create({
    code,
    message: { key: 'k', fallback: 'f' },
    ...(reason === undefined ? {} : { details: { reason } }),
  });

interface Calls {
  pr: unknown[];
  issue: unknown[];
}

function make(opts: { prPages?: Record<string, unknown[][]> } = {}) {
  const fs = new InMemoryFileSystem();
  seedRepos(fs, ...paths.filter((p) => p !== '/r/gone'));
  const sessions = new FakeSessions();
  const calls: Calls = { pr: [], issue: [] };
  const service = new LaunchpadService({
    workspaces: { get: (id) => Promise.resolve(id === 'w' ? ok(workspace) : err(e('NotFound'))) },
    sessions,
    fs,
    status: {
      get: (s) =>
        Promise.resolve(ok(s.id === 's:/r/lib' ? status([entry('x', '.', 'M')]) : status([]))),
    },
    pullRequests: {
      list: (s, q) => {
        calls.pr.push(q);
        if (s.id === 's:/r/off') return Promise.resolve(err(e('NotFound', 'noHostedRemote')));
        if (s.id === 's:/r/lib' && q?.filter === 'mine')
          return Promise.resolve(err(e('AuthFailed')));
        const pages = opts.prPages?.[s.id];
        if (pages !== undefined) {
          const idx = q?.cursor === undefined ? 0 : Number(q.cursor);
          return Promise.resolve(
            ok({
              items: pages[idx] ?? [],
              nextCursor: idx + 1 < pages.length ? String(idx + 1) : null,
            } as never),
          );
        }
        const items =
          s.id === 's:/r/lib'
            ? [pr(9, { webUrl: 'https://h/lib/pull/9', title: 'Lib change' })]
            : [pr(1), pr(2, { draft: true })];
        return Promise.resolve(ok({ items, nextCursor: null } as never));
      },
    },
    issues: {
      list: (s, q) => {
        calls.issue.push(q);
        if (s.id === 's:/r/off') return Promise.resolve(err(e('PreconditionFailed', 'noTracker')));
        return Promise.resolve(
          ok({ items: s.id === 's:/r/lib' ? [] : [issue(5)], nextCursor: null } as never),
        );
      },
    },
  });
  return { service, sessions, calls };
}

describe('LaunchpadService', () => {
  it('aggregates PRs, issues and WIP, deduplicating shared hosted items', async () => {
    const { service } = make();
    const r = value(await service.items('w'));
    // app and clone share the same hosted PRs / issue: they appear once, under `app`.
    expect(r.items.map((i) => i.id)).toEqual([
      'wip:lib',
      'issue:https://h/app/issues/5',
      'pr:https://h/lib/pull/9',
      'pr:https://h/app/pull/2',
      'pr:https://h/app/pull/1',
    ]);
    expect(r.counts).toEqual({ pr: 3, issue: 1, wip: 1 });
    expect(r.items.find((i) => i.id === 'pr:https://h/app/pull/1')?.repoId).toBe('app');
    expect(r.skipped.map((s) => [s.repoId, s.source, s.reason])).toEqual(
      expect.arrayContaining([
        ['off', 'pr', 'notHosted'],
        ['off', 'issue', 'noTracker'],
        ['gone', 'repo', 'missing'],
      ]),
    );
    expect(r.failures).toEqual([]);
    expect(r.truncated).toBe(false);
  });
  it('filters by kind, text, drafts, repository and state', async () => {
    const { service, calls } = make();
    expect(value(await service.items('w', { kinds: ['wip'] })).items.map((i) => i.kind)).toEqual([
      'wip',
    ]);
    expect(calls.pr).toEqual([]);
    expect(
      value(await service.items('w', { kinds: ['pr'], text: 'LIB CHANGE' })).items.map(
        (i) => i.title,
      ),
    ).toEqual(['Lib change']);
    expect(
      value(await service.items('w', { kinds: ['pr', 'issue'], text: '#5' })).items.map(
        (i) => i.kind,
      ),
    ).toEqual(['issue']);
    expect(
      value(await service.items('w', { kinds: ['pr'], drafts: false, repoIds: ['app'] })).items,
    ).toHaveLength(1);
    await service.items('w', { kinds: ['pr'], state: 'all', repoIds: ['app'] });
    expect(calls.pr.at(-1)).toMatchObject({ state: 'all', perPage: 50 });
  });
  it('maps scopes to provider filters and reports anonymous access as a failure', async () => {
    const { service, calls } = make();
    const r = value(await service.items('w', { scope: 'mine', kinds: ['pr', 'issue'] }));
    expect(calls.pr[0]).toMatchObject({ filter: 'mine' });
    expect(calls.issue[0]).toMatchObject({ author: '@me' });
    expect(r.failures.map((f) => [f.repoId, f.source, f.error.code])).toEqual([
      ['lib', 'pr', 'AuthFailed'],
    ]);
    const a = make();
    await a.service.items('w', { scope: 'assigned', kinds: ['issue'] });
    expect(a.calls.issue[0]).toMatchObject({ assignee: '@me' });
    const rr = make();
    const rv = value(
      await rr.service.items('w', { scope: 'reviewRequested', kinds: ['issue'], repoIds: ['app'] }),
    );
    expect(rv.skipped[0]).toMatchObject({ source: 'issue', reason: 'notApplicable' });
    expect(rr.calls.issue).toEqual([]);
  });
  it('follows pagination up to maxPages and flags truncation', async () => {
    const pages = { 's:/r/app': [[pr(1)], [pr(2)], [pr(3)]] };
    const { service } = make({ prPages: pages });
    const two = value(await service.items('w', { kinds: ['pr'], repoIds: ['app'] }));
    expect(two.items).toHaveLength(2);
    expect(two.truncated).toBe(true);
    const all = value(
      await service.items('w', { kinds: ['pr'], repoIds: ['app'] }, { maxPages: 5 }),
    );
    expect(all.items).toHaveLength(3);
    expect(all.truncated).toBe(false);
  });
  it('clamps the paging options', async () => {
    const pages = { 's:/r/app': Array.from({ length: 30 }, (_, i) => [pr(i + 1)]) };
    const { service, calls } = make({ prPages: pages });
    const none = value(
      await service.items('w', { kinds: ['pr'], repoIds: ['app'] }, { maxPages: 0 }),
    );
    expect(none.items).toHaveLength(1);
    expect(none.truncated).toBe(true);
    calls.pr.length = 0;
    const huge = value(
      await service.items(
        'w',
        { kinds: ['pr'], repoIds: ['app'] },
        { maxPages: 1e9, perPage: 10_000 },
      ),
    );
    expect(huge.items).toHaveLength(20);
    expect(calls.pr).toHaveLength(20);
    expect(calls.pr[0]).toMatchObject({ perPage: 100 });
  });
  it('limits items but still counts them', async () => {
    const { service } = make();
    const r = value(await service.items('w', {}, {}));
    const limited = value(await service.items('w', { limit: 2 }));
    expect(limited.items).toHaveLength(2);
    expect(limited.truncated).toBe(true);
    expect(limited.counts).toEqual(r.counts);
  });
  it('validates input and handles abort', async () => {
    const { service } = make();
    expect(errorCode(await service.items('zz'))).toBe('NotFound');
    expect(errorCode(await service.items('w', { limit: 0 }))).toBe('InvalidArgument');
    expect(errorCode(await service.items('w', { kinds: ['nope' as never] }))).toBe(
      'InvalidArgument',
    );
    const c = new AbortController();
    c.abort();
    expect(errorCode(await service.items('w', {}, { signal: c.signal }))).toBe('Cancelled');
  });
  it('reports session failures per repository and closes sessions', async () => {
    const { service, sessions } = make();
    sessions.failOpen.set('/r/lib', e('Io'));
    const r = value(await service.items('w'));
    expect(r.failures.map((f) => [f.repoId, f.source])).toEqual([['lib', 'repo']]);
    expect(sessions.closed.length).toBe(sessions.opened.length);
  });
});

describe('item helpers', () => {
  const base = { repoId: 'r', repoPath: '/r', repoName: 'Rëpo', webUrl: null };
  const a: LaunchpadItem = {
    ...base,
    id: 'pr:a',
    kind: 'pr',
    title: 'Fix',
    updatedAt: 5,
    number: 1,
    state: 'open',
    draft: false,
    author: 'x',
    headBranch: 'h',
    baseBranch: 'b',
    reviewState: 'none',
    mergeable: null,
    labels: ['L'],
  };
  it('matches text case- and width-insensitively over several fields', () => {
    expect(matchesText(a, 'rëpo')).toBe(true);
    expect(matchesText(a, 'ＦＩＸ'.normalize('NFKC').toLowerCase())).toBe(true);
    expect(matchesText(a, 'l')).toBe(true);
    expect(matchesText(a, 'zzz')).toBe(false);
  });
  it('orders WIP first, then newest, then id', () => {
    const wip = {
      ...base,
      id: 'wip:r',
      kind: 'wip',
      title: 't',
      updatedAt: null,
      wip: {},
    } as unknown as LaunchpadItem;
    const older: LaunchpadItem = { ...a, id: 'pr:b', updatedAt: 1 };
    const sorted = [older, a, wip].sort(compareItems);
    expect(sorted.map((i) => i.id)).toEqual(['wip:r', 'pr:a', 'pr:b']);
    expect(compareItems({ ...a, id: 'pr:a' }, { ...a, id: 'pr:z' })).toBeLessThan(0);
    expect(compareItems(wip, wip)).toBe(0);
  });
});
