import { describe, expect, it } from 'vitest';

import { RefDecorator, unsafeOid, unsafeRefName, type Ref } from '@git-averse/domain';
import { AppError } from '@git-averse/kernel';

import { FakeRepo } from './__fixtures__/fake-repo.js';
import { codeOf, must } from './__fixtures__/fakes.js';
import { harness } from './__fixtures__/harness.js';
import {
  PrDecorationLoader,
  PrDecorationProvider,
  type PrDecorationSnapshot,
} from './decorations.js';
import type { HostedPullRequest } from './ports.js';
import { RemoteMatcher } from './remote-matcher.js';
import { DefaultTrackerService } from './trackers.js';

const base = { host: 'fake.example', owner: 'acme', name: 'app' };
const fork = { host: 'fake.example', owner: 'bob', name: 'app' };
const sha = (c: string) => c.repeat(40);

function ref(name: string, oidChar: string, upstream?: string): Ref {
  return {
    name: unsafeRefName(name),
    oid: unsafeOid(sha(oidChar)),
    objectType: 'commit',
    isHead: false,
    ...(upstream === undefined ? {} : { upstream: unsafeRefName(upstream) }),
  };
}

function pr(
  n: number,
  o: Partial<HostedPullRequest> & { head: HostedPullRequest['head'] },
): HostedPullRequest {
  return {
    number: n,
    title: `PR ${String(n)}`,
    body: '',
    state: 'open',
    draft: false,
    author: { login: 'ann' },
    webUrl: `https://fake.example/acme/app/pull/${String(n)}`,
    base: { ref: 'main', sha: sha('0'), repo: base, cloneUrl: null },
    labels: [],
    assignees: [],
    reviewers: [],
    reviewState: 'approved',
    mergeable: true,
    createdAt: 1,
    updatedAt: n,
    mergedAt: null,
    ...o,
  };
}

describe('PrDecorationProvider (F-004, F-119, F-124)', () => {
  const open = pr(7, {
    head: { ref: 'feature', sha: sha('b'), repo: base, cloneUrl: null },
    draft: true,
  });
  const merged = pr(5, {
    state: 'merged',
    head: { ref: 'done', sha: sha('d'), repo: base, cloneUrl: null },
  });
  const closedOld = pr(4, {
    state: 'closed',
    updatedAt: 1,
    head: { ref: 'feature', sha: sha('9'), repo: base, cloneUrl: null },
  });
  const snapshot: PrDecorationSnapshot = {
    providerId: 'fake',
    entries: [
      { remote: 'origin', branch: 'feature', pullRequest: closedOld },
      { remote: 'origin', branch: 'feature', pullRequest: open },
      { remote: 'origin', branch: 'done', pullRequest: merged },
    ],
    ci: {
      [sha('b')]: { sha: sha('b'), state: 'failure', checks: [], url: 'https://ci/b' },
      [sha('e')]: { sha: sha('e'), state: 'none', checks: [], url: null },
      [sha('f')]: { sha: sha('f'), state: 'success', checks: [], url: null },
    },
    issueLinks: {
      'fix/42-x': {
        providerId: 'fake',
        host: 'fake.example',
        owner: 'acme',
        name: 'app',
        number: 42,
        key: '#42',
        title: 'x',
        webUrl: 'https://i/42',
      },
    },
    partial: false,
  };

  it('badges remote branches, tracking local branches, CI and issue links', () => {
    const p = new PrDecorationProvider();
    const changes: number[] = [];
    p.events.on('decorations.changed', (e) => changes.push(e.entries));
    p.update(snapshot);
    expect(changes).toEqual([3]);
    expect(p.decorationsFor(ref('refs/remotes/origin/feature', 'b'))).toEqual([
      {
        kind: 'pr',
        text: '#7',
        data: {
          number: 7,
          url: open.webUrl,
          state: 'open',
          draft: true,
          review: 'approved',
          provider: 'fake',
        },
      },
      {
        kind: 'ci',
        text: 'failure',
        data: { state: 'failure', sha: sha('b'), url: 'https://ci/b' },
      },
    ]);
    expect(
      p
        .decorationsFor(ref('refs/heads/local-name', 'b', 'refs/remotes/origin/feature'))
        .map((d) => d.kind),
    ).toEqual(['pr', 'ci']);
    expect(p.decorationsFor(ref('refs/heads/done', 'd', 'refs/remotes/origin/done'))).toEqual([
      { kind: 'mergedPr', text: '#5', data: { number: 5, url: merged.webUrl, provider: 'fake' } },
    ]);
    expect(p.decorationsFor(ref('refs/heads/fix/42-x', 'e'))).toEqual([
      { kind: 'issue', text: '#42', data: { number: 42, url: 'https://i/42', provider: 'fake' } },
    ]);
    expect(p.decorationsFor(ref('refs/heads/plain', 'f'))).toEqual([
      { kind: 'ci', text: 'success', data: { state: 'success', sha: sha('f') } },
    ]);
    expect(p.decorationsFor(ref('refs/tags/v1', 'b'))).toEqual([]);
    expect(p.decorationsFor(ref('refs/heads/x', '1', 'refs/heads/main'))).toEqual([]);
    expect(p.decorationsFor(ref('refs/heads/constructor', '1'))).toEqual([]);
  });

  it('plugs into RefDecorator and clears', () => {
    const p = new PrDecorationProvider();
    p.update(snapshot);
    const d = new RefDecorator([p]);
    const labels = d.decorate(
      [
        ref('refs/heads/feature', 'b', 'refs/remotes/origin/feature'),
        ref('refs/remotes/origin/feature', 'b'),
      ],
      { kind: 'branch', ref: unsafeRefName('refs/heads/feature'), oid: unsafeOid(sha('b')) },
      { isVisible: () => true, includeHead: true },
    );
    const row = labels.get(unsafeOid(sha('b')));
    expect(row?.[0]?.decorations.map((x) => x.kind)).toEqual(['pr', 'ci']);
    p.clear();
    expect(p.snapshot.entries).toEqual([]);
    expect(p.decorationsFor(ref('refs/remotes/origin/feature', 'b'))).toEqual([]);
  });

  it('a throwing listener does not prevent the update', () => {
    const p = new PrDecorationProvider();
    p.events.on('decorations.changed', () => {
      throw new Error('ui');
    });
    p.update(snapshot);
    expect(p.snapshot).toBe(snapshot);
  });
});

describe('PrDecorationLoader', () => {
  function setup(o: { trackers?: boolean; mergedLimit?: number; maxCi?: number } = {}) {
    const h = harness();
    h.world.addRepo('bob', 'app', { fork: true, parent: base });
    h.world.addPull(base, {
      number: 1,
      head: { ref: 'feature', sha: sha('b'), repo: base, cloneUrl: null },
    });
    h.world.addPull(base, {
      number: 2,
      head: { ref: 'fix', sha: sha('c'), repo: fork, cloneUrl: null },
    });
    h.world.addPull(base, {
      number: 3,
      head: { ref: 'gone', sha: sha('e'), repo: null, cloneUrl: null },
    });
    h.world.addPull(base, {
      number: 4,
      state: 'merged',
      head: { ref: 'old', sha: sha('d'), repo: base, cloneUrl: null },
    });
    h.world.ci.set(sha('b'), { sha: sha('b'), state: 'success', checks: [], url: null });
    const repo = new FakeRepo()
      .addRemote('origin', 'https://fake.example/acme/app.git')
      .addRemote('bob', 'https://fake.example/bob/app.git');
    const matcher = new RemoteMatcher({
      registry: h.registry,
      accounts: h.accounts,
      remotes: repo.deps.remoteList,
    });
    const trackers = new DefaultTrackerService({ store: h.store });
    const loader = new PrDecorationLoader({
      matcher,
      ...(o.trackers === false ? {} : { trackers }),
      ...(o.mergedLimit === undefined ? {} : { mergedLimit: o.mergedLimit }),
      ...(o.maxCi === undefined ? {} : { maxCiLookups: o.maxCi }),
    });
    return { h, repo, loader, trackers, s: repo.session };
  }

  it('loads open and merged PRs onto the remotes of their head repositories, CI and links', async () => {
    const t = setup();
    must(
      await t.trackers.link(t.s.id, 'fix/9', {
        providerId: 'fake',
        host: 'fake.example',
        owner: 'acme',
        name: 'app',
        number: 9,
        key: '#9',
        title: 't',
        webUrl: 'u',
      }),
    );
    const snap = must(await t.loader.load(t.s));
    expect(
      snap.entries.map((e) => `${e.remote}/${e.branch}#${String(e.pullRequest.number)}`),
    ).toEqual(['origin/feature#1', 'bob/fix#2', 'origin/old#4']);
    expect(Object.keys(snap.ci).sort()).toEqual([sha('b'), sha('c'), sha('e')].sort());
    expect(snap.ci[sha('b')]?.state).toBe('success');
    expect(Object.keys(snap.issueLinks)).toEqual(['fix/9']);
    expect(snap.partial).toBe(false);
    expect(snap.providerId).toBe('fake');
  });

  it('caps CI lookups, skips merged PRs when disabled, and works without trackers', async () => {
    const t = setup({ mergedLimit: 0, maxCi: 1, trackers: false });
    const snap = must(await t.loader.load(t.s));
    expect(snap.entries.map((e) => e.pullRequest.number)).toEqual([1, 2]);
    expect(Object.keys(snap.ci)).toEqual([sha('b')]);
    expect(snap.issueLinks).toEqual({});
  });

  it('best effort: merged list, CI and link failures mark partial; an open circuit stops CI', async () => {
    const t = setup();
    const io = AppError.create({
      code: 'Io',
      message: { key: 'k', fallback: 'x' },
      retryable: true,
    });
    // The first list call is the open PRs: let it pass, fail the merged one.
    let n = 0;
    const orig = t.h.world.run.bind(t.h.world);
    t.h.world.run = ((
      method: string,
      ...rest: Parameters<typeof orig> extends [string, ...infer R] ? R : never
    ) => {
      if (method === 'pullRequests.list' && n++ === 1)
        return Promise.resolve({ ok: false, error: io });
      if (method === 'ciStatus')
        return Promise.resolve({
          ok: false,
          error: AppError.create({
            code: 'Io',
            message: { key: 'k', fallback: 'x' },
            retryable: true,
            details: { reason: 'circuitOpen' },
          }),
        });
      return orig(method, ...rest);
    }) as typeof orig;
    t.trackers.links = () => Promise.resolve({ ok: false, error: io });
    const snap = must(await t.loader.load(t.s));
    expect(snap.partial).toBe(true);
    expect(snap.issueLinks).toEqual({});
    expect(snap.entries.map((e) => e.pullRequest.number)).toEqual([1, 2]);
    expect(snap.ci).toEqual({});
    expect(t.h.world.callsOf('ciStatus')).toHaveLength(0);
  });

  it('a non-circuit CI failure continues with the next head', async () => {
    const t = setup();
    t.h.world.failNext(
      'ciStatus',
      AppError.create({ code: 'NotFound', message: { key: 'k', fallback: 'x' } }),
    );
    const snap = must(await t.loader.load(t.s));
    expect(snap.partial).toBe(true);
    expect(Object.keys(snap.ci)).toHaveLength(2);
  });

  it('cancellation stops CI lookups; open-PR and remote errors fail the load', async () => {
    const t = setup();
    const ac = new AbortController();
    const orig = t.h.world.run.bind(t.h.world);
    t.h.world.run = ((...a: Parameters<typeof orig>) => {
      if (a[0] === 'ciStatus') ac.abort();
      return orig(...a);
    }) as typeof orig;
    const p = t.loader.load(t.s, { signal: ac.signal });
    const r = await p;
    expect(r.ok ? r.value.partial : r.error.code).toBe(true);
    const u = setup();
    u.h.world.failNext(
      'pullRequests.list',
      AppError.create({ code: 'AuthFailed', message: { key: 'k', fallback: 'x' } }),
    );
    expect(codeOf(await u.loader.load(u.s))).toBe('AuthFailed');
    const v = setup();
    v.repo.remotes.splice(0);
    expect(codeOf(await v.loader.load(v.s))).toBe('NotFound');
    const w = setup();
    w.h.store.failNext('read', 'Io');
    expect(codeOf(await w.loader.load(w.s))).toBe('Io');
  });
});
