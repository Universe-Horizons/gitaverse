import { describe, expect, it } from 'vitest';

import { AppError, ok } from '@git-averse/kernel';

import { FakeRepo } from './__fixtures__/fake-repo.js';
import { codeOf, must } from './__fixtures__/fakes.js';
import { annToken, harness } from './__fixtures__/harness.js';
import type { HostedPullRequest } from './ports.js';
import {
  PullRequestService,
  defaultWorktreePath,
  forkRemoteName,
  type PullRequestRefFetcher,
} from './pull-requests.js';
import { RemoteMatcher } from './remote-matcher.js';

const base = { host: 'fake.example', owner: 'acme', name: 'app' };
const fork = { host: 'fake.example', owner: 'bob', name: 'app' };
const originUrl = 'https://fake.example/acme/app.git';
const forkUrl = 'https://fake.example/bob/app.git';

async function setup(
  o: {
    account?: boolean;
    refFetcher?: PullRequestRefFetcher;
    remotes?: (r: FakeRepo) => void;
  } = {},
) {
  const h = harness();
  h.world.addRepo('bob', 'app', { fork: true, parent: base, httpsCloneUrl: forkUrl });
  const repo = new FakeRepo();
  if (o.remotes === undefined) repo.addRemote('origin', originUrl);
  else o.remotes(repo);
  repo.serverBranches.set(originUrl, { main: 'a', feature: 'b' });
  repo.serverBranches.set(forkUrl, { fix: 'c', main: 'd' });
  if (o.account !== false) must(await h.accounts.connect({ providerId: 'fake', token: annToken }));
  const matcher = new RemoteMatcher({
    registry: h.registry,
    accounts: h.accounts,
    remotes: repo.deps.remoteList,
  });
  const deps = repo.prDeps;
  const service = new PullRequestService({
    matcher,
    ...deps,
    ...(o.refFetcher === undefined ? {} : { refFetcher: o.refFetcher }),
  });
  const samePr = h.world.addPull(base, {
    number: 1,
    head: { ref: 'feature', sha: 'b'.repeat(40), repo: base, cloneUrl: originUrl },
    author: { login: 'ann' },
    assignees: [{ login: 'bob' }],
    reviewers: [{ login: 'ann' }],
  });
  const forkPr = h.world.addPull(base, {
    number: 2,
    head: { ref: 'fix', sha: 'c'.repeat(40), repo: fork, cloneUrl: forkUrl },
    author: { login: 'bob' },
  });
  const gonePr = h.world.addPull(base, {
    number: 3,
    head: { ref: 'old', sha: 'e'.repeat(40), repo: null, cloneUrl: null },
    author: { login: 'carol' },
  });
  return { h, repo, service, samePr, forkPr, gonePr, s: repo.session };
}

describe('PullRequestService.list (F-105)', () => {
  it('lists open PRs of the primary remote with quick filters', async () => {
    const t = await setup();
    const all = must(await t.service.list(t.s));
    expect(all.items.map((p) => p.number)).toEqual([1, 2, 3]);
    expect(must(await t.service.list(t.s, { filter: 'mine' })).items.map((p) => p.number)).toEqual([
      1,
    ]);
    expect(
      must(await t.service.list(t.s, { filter: 'reviewRequested' })).items.map((p) => p.number),
    ).toEqual([1]);
    expect(must(await t.service.list(t.s, { filter: 'assigned' })).items).toEqual([]);
    expect(must(await t.service.list(t.s, { author: '@me' })).items.map((p) => p.number)).toEqual([
      1,
    ]);
    expect(
      must(await t.service.list(t.s, { reviewer: '@me', filter: 'all' })).items.map(
        (p) => p.number,
      ),
    ).toEqual([1]);
    expect(
      must(await t.service.list(t.s, { author: 'bob', perPage: 1 })).items.map((p) => p.number),
    ).toEqual([2]);
    const q = t.h.world.callsOf('pullRequests.list').at(-1)?.args[1];
    expect(q).toEqual({ author: 'bob', perPage: 1 });
  });

  it('personal filters need an account; other lists work anonymously', async () => {
    const t = await setup({ account: false });
    expect(must(await t.service.list(t.s)).items).toHaveLength(3);
    for (const filter of ['mine', 'assigned', 'reviewRequested'] as const) {
      const r = await t.service.list(t.s, { filter });
      expect(codeOf(r)).toBe('AuthFailed');
      expect(!r.ok && r.error.details['reason']).toBe('anonymous');
    }
  });

  it('prefers upstream over origin; an explicit remote wins; no hosted remote is NotFound', async () => {
    const t = await setup({
      remotes: (r) =>
        r
          .addRemote('origin', forkUrl)
          .addRemote('upstream', originUrl)
          .addRemote('local', '/srv/x.git'),
    });
    must(await t.service.list(t.s));
    expect(t.h.world.callsOf('pullRequests.list').at(-1)?.args[0]).toEqual(base);
    expect(must(await t.service.context(t.s, 'origin')).repo).toEqual(fork);
    expect(must(await t.service.context(t.s, 'nope')).remote).toBe('upstream');
    const none = await setup({ remotes: (r) => r.addRemote('origin', '/srv/x.git') });
    const r = await none.service.list(none.s);
    expect(codeOf(r)).toBe('NotFound');
    expect(!r.ok && r.error.details['reason']).toBe('noHostedRemote');
  });

  it('remote listing and account errors pass through', async () => {
    const t = await setup();
    t.repo.fail.set('list', AppError.create({ code: 'Io', message: { key: 'k', fallback: 'x' } }));
    expect(codeOf(await t.service.list(t.s))).toBe('Io');
    t.h.store.failNext('read', 'Io');
    expect(codeOf(await t.service.list(t.s))).toBe('Io');
  });
});

describe('PullRequestService detail, merge, review, diff (F-114–F-116)', () => {
  it('get / forBranch / diff / merge / review go to the provider', async () => {
    const t = await setup();
    expect(must(await t.service.get(t.s, 2)).head.ref).toBe('fix');
    expect(must(await t.service.forBranch(t.s, 'feature'))?.number).toBe(1);
    expect(must(await t.service.forBranch(t.s, 'nothing'))).toBeUndefined();
    expect(must(await t.service.diff(t.s, 1))).toContain('diff --git');
    expect(
      must(
        await t.service.review(t.s, 1, {
          event: 'requestChanges',
          body: 'x',
          comments: [{ path: 'a.txt', line: 3, side: 'right', body: 'use y', suggestion: 'y' }],
        }),
      ).state,
    ).toBe('requestChanges');
    expect(
      must(await t.service.merge(t.s, 1, { method: 'squash', expectedHeadSha: 'b'.repeat(40) })),
    ).toEqual({ merged: true, sha: 'a'.repeat(40) });
    expect(must(await t.service.get(t.s, 1)).state).toBe('merged');
    expect(codeOf(await t.service.merge(t.s, 2, { method: 'merge', expectedHeadSha: 'x' }))).toBe(
      'PreconditionFailed',
    );
  });

  it('validates numbers and review comments before any request', async () => {
    const t = await setup();
    const before = t.h.world.calls.length;
    for (const n of [0, -1, 1.5, Number.NaN, 2 ** 60]) {
      expect(codeOf(await t.service.get(t.s, n))).toBe('InvalidArgument');
      expect(codeOf(await t.service.merge(t.s, n, { method: 'merge' }))).toBe('InvalidArgument');
      expect(codeOf(await t.service.diff(t.s, n))).toBe('InvalidArgument');
      expect(
        codeOf(await t.service.review(t.s, n, { event: 'comment', body: '', comments: [] })),
      ).toBe('InvalidArgument');
      expect(codeOf(await t.service.checkout(t.s, n))).toBe('InvalidArgument');
    }
    for (const c of [
      { path: '', line: 1 },
      { path: 'a', line: 0 },
      { path: 'a', line: 1.5 },
    ]) {
      expect(
        codeOf(
          await t.service.review(t.s, 1, {
            event: 'comment',
            body: '',
            comments: [{ ...c, side: 'left', body: 'b' }],
          }),
        ),
      ).toBe('InvalidArgument');
    }
    expect(t.h.world.calls.length).toBe(before);
  });

  it('context errors pass through every operation', async () => {
    const t = await setup({ remotes: (r) => r.addRemote('origin', '/local') });
    expect(codeOf(await t.service.get(t.s, 1))).toBe('NotFound');
    expect(codeOf(await t.service.merge(t.s, 1, { method: 'merge' }))).toBe('NotFound');
    expect(
      codeOf(await t.service.review(t.s, 1, { event: 'comment', body: '', comments: [] })),
    ).toBe('NotFound');
    expect(codeOf(await t.service.diff(t.s, 1))).toBe('NotFound');
    expect(codeOf(await t.service.forBranch(t.s, 'x'))).toBe('NotFound');
    expect(codeOf(await t.service.templates(t.s))).toBe('NotFound');
    expect(codeOf(await t.service.create(t.s, { title: 't', branch: 'b' }))).toBe('NotFound');
    expect(codeOf(await t.service.checkout(t.s, 1))).toBe('NotFound');
  });

  it('provider errors of forBranch pass through', async () => {
    const t = await setup();
    t.h.world.failNext(
      'pullRequests.list',
      AppError.create({ code: 'Io', message: { key: 'k', fallback: 'x' } }),
    );
    expect(codeOf(await t.service.forBranch(t.s, 'feature'))).toBe('Io');
  });
});

describe('PullRequestService.create (F-104, F-113)', () => {
  it('defaults the base to the default branch and the body to the first template', async () => {
    const t = await setup();
    t.h.world.templates.set('acme/app', [
      { name: 'default', body: '## Summary\n' },
      { name: 'bugfix.md', body: '## Bug\n' },
    ]);
    t.repo.addBranch('topic', 'origin/topic');
    const pr = must(
      await t.service.create(t.s, {
        title: '  Add topic  ',
        branch: 'refs/heads/topic',
        draft: true,
        labels: ['x'],
        reviewers: ['bob'],
        assignees: ['ann'],
      }),
    );
    expect(pr).toMatchObject({
      title: 'Add topic',
      body: '## Summary\n',
      draft: true,
      base: { ref: 'main' },
      head: { ref: 'topic', repo: base },
    });
    expect(pr.reviewers).toEqual([{ login: 'bob' }]);
    const named = must(
      await t.service.create(t.s, {
        title: 'B',
        branch: 'other',
        template: 'BUGFIX.md',
        base: 'dev',
      }),
    );
    expect(named.body).toBe('## Bug\n');
    expect(named.base.ref).toBe('dev');
    expect(
      must(await t.service.create(t.s, { title: 'C', branch: 'c2', body: 'explicit' })).body,
    ).toBe('explicit');
    expect(must(await t.service.templates(t.s))).toHaveLength(2);
  });

  it('a head pushed to a fork (headRemote or upstream remote) becomes a cross-repository PR', async () => {
    const t = await setup({
      remotes: (r) => r.addRemote('origin', originUrl).addRemote('bob', forkUrl),
    });
    const viaRemote = must(
      await t.service.create(t.s, { title: 'Fork', branch: 'fix2', headRemote: 'bob', body: '' }),
    );
    expect(viaRemote.head.repo).toEqual(fork);
    t.repo.addBranch('fix3', 'bob/fix3');
    const viaUpstream = must(
      await t.service.create(t.s, { title: 'Fork 2', branch: 'fix3', body: '' }),
    );
    expect(viaUpstream.head.repo).toEqual(fork);
    t.repo.addBranch('local-only');
    expect(
      must(await t.service.create(t.s, { title: 'L', branch: 'local-only', body: '' })).head.repo,
    ).toEqual(base);
    t.repo.addBranch('weird', 'mirror/weird');
    expect(
      must(await t.service.create(t.s, { title: 'W', branch: 'weird', body: '' })).head.repo,
    ).toEqual(base);
    expect(
      codeOf(
        await t.service.create(t.s, { title: 'X', branch: 'b', headRemote: 'nope', body: '' }),
      ),
    ).toBe('NotFound');
  });

  it('validates title, branch, base; missing template is NotFound; provider refusals pass through', async () => {
    const t = await setup();
    expect(codeOf(await t.service.create(t.s, { title: ' ', branch: 'b' }))).toBe(
      'InvalidArgument',
    );
    expect(codeOf(await t.service.create(t.s, { title: 'x'.repeat(1025), branch: 'b' }))).toBe(
      'InvalidArgument',
    );
    expect(codeOf(await t.service.create(t.s, { title: 't', branch: '' }))).toBe('InvalidArgument');
    expect(codeOf(await t.service.create(t.s, { title: 't', branch: 'main' }))).toBe(
      'InvalidArgument',
    );
    expect(codeOf(await t.service.create(t.s, { title: 't', branch: 'b', template: 'nope' }))).toBe(
      'NotFound',
    );
    must(await t.service.create(t.s, { title: 't', branch: 'dup', body: '' }));
    expect(codeOf(await t.service.create(t.s, { title: 't', branch: 'dup', body: '' }))).toBe(
      'PreconditionFailed',
    );
    const r = t.h.world.repos.get('acme/app');
    if (r === undefined) throw new Error('x');
    t.h.world.repos.set('acme/app', { ...r, defaultBranch: null });
    expect(codeOf(await t.service.create(t.s, { title: 't', branch: 'b2' }))).toBe(
      'InvalidArgument',
    );
    t.h.world.failNext(
      'repo',
      AppError.create({ code: 'Io', message: { key: 'k', fallback: 'x' } }),
    );
    expect(codeOf(await t.service.create(t.s, { title: 't', branch: 'b3' }))).toBe('Io');
    t.h.world.failNext(
      'templates',
      AppError.create({ code: 'Io', message: { key: 'k', fallback: 'x' } }),
    );
    expect(codeOf(await t.service.create(t.s, { title: 't', branch: 'b4', base: 'main' }))).toBe(
      'Io',
    );
  });
});

describe('PullRequestService.checkout (F-106)', () => {
  it('same repository: fetches origin and creates the head branch tracking it', async () => {
    const t = await setup();
    const r = must(await t.service.checkout(t.s, 1));
    expect(r).toMatchObject({
      branch: 'feature',
      remote: 'origin',
      addedRemote: false,
      reusedBranch: false,
      tracking: true,
      startPoint: 'origin/feature',
    });
    expect(r.journalEntryIds.length).toBe(3);
    expect(t.repo.calls).toEqual([
      'fetch origin',
      'checkout origin/feature -b feature refuse',
      'upstream feature origin/feature',
    ]);
    expect(t.repo.refs.find((x) => x.name === 'refs/heads/feature')?.upstream).toBe(
      'refs/remotes/origin/feature',
    );
  });

  it('a failed upstream setting keeps the checkout and reports tracking: false', async () => {
    const t = await setup();
    t.repo.fail.set(
      'upstream',
      AppError.create({ code: 'Io', message: { key: 'k', fallback: 'x' } }),
    );
    const r = must(await t.service.checkout(t.s, 1));
    expect(r.tracking).toBe(false);
    expect(r.journalEntryIds).toHaveLength(2);
  });

  it('reuses a local branch that already tracks the head', async () => {
    const t = await setup();
    t.repo.addBranch('feature', 'origin/feature');
    const r = must(await t.service.checkout(t.s, t.samePr, { policy: 'autostash' }));
    expect(r.reusedBranch).toBe(true);
    expect(r.tracking).toBe(true);
    expect(t.repo.calls).toEqual(['fetch origin', 'checkout feature autostash']);
    expect(t.h.world.callsOf('pullRequests.get')).toHaveLength(0);
  });

  it('an unrelated branch of the same name: falls back to pr/<n>; both taken is PreconditionFailed', async () => {
    const t = await setup();
    t.repo.addBranch('feature');
    expect(must(await t.service.checkout(t.s, 1)).branch).toBe('pr/1');
    const u = await setup();
    u.repo.addBranch('feature').addBranch('pr/1', 'origin/other');
    const r = await u.service.checkout(u.s, 1);
    expect(codeOf(r)).toBe('PreconditionFailed');
    expect(!r.ok && r.error.details['reason']).toBe('branchExists');
    expect(must(await u.service.checkout(u.s, 1, { branchName: 'review/feature' })).branch).toBe(
      'review/feature',
    );
  });

  it('fork: adds the fork remote, fetches it, and names the branch owner-branch', async () => {
    const t = await setup();
    const r = must(await t.service.checkout(t.s, 2));
    expect(r).toMatchObject({
      branch: 'bob-fix',
      remote: 'bob',
      addedRemote: true,
      startPoint: 'bob/fix',
    });
    expect(r.journalEntryIds).toHaveLength(4);
    expect(t.repo.calls).toEqual([
      `remote add bob ${forkUrl}`,
      'fetch bob',
      'checkout bob/fix -b bob-fix refuse',
      'upstream bob-fix bob/fix',
    ]);
  });

  it('fork: an existing remote for the fork is reused; a taken remote name gets a suffix', async () => {
    const t = await setup({
      remotes: (r) =>
        r.addRemote('origin', originUrl).addRemote('mirror-of-bob', `git@fake.example:bob/app.git`),
    });
    t.repo.serverBranches.set('git@fake.example:bob/app.git', { fix: 'c' });
    const r = must(await t.service.checkout(t.s, 2));
    expect(r.remote).toBe('mirror-of-bob');
    expect(r.addedRemote).toBe(false);
    const u = await setup({
      remotes: (x) => x.addRemote('origin', originUrl).addRemote('bob', '/srv/other.git'),
    });
    expect(must(await u.service.checkout(u.s, 2)).remote).toBe('bob-2');
  });

  it('deleted fork: fetches the provider PR ref into origin/pr/<n>', async () => {
    const fetched: string[] = [];
    const t = await setup({
      refFetcher: {
        fetchRef: (_s, remote, refspec) => {
          fetched.push(`${remote} ${refspec}`);
          return Promise.resolve(ok(undefined));
        },
      },
    });
    const r = must(await t.service.checkout(t.s, 3));
    expect(fetched).toEqual(['origin +refs/pull/3/head:refs/remotes/origin/pr/3']);
    expect(r).toMatchObject({
      branch: 'old',
      startPoint: 'origin/pr/3',
      remote: 'origin',
      addedRemote: false,
    });
    expect(t.repo.calls).toEqual(['checkout origin/pr/3 -b old refuse']);
    expect(r.tracking).toBe(false);
  });

  it('deleted fork without a ref fetcher or checkoutRef is NotFound (headUnavailable)', async () => {
    const t = await setup();
    const r = await t.service.checkout(t.s, 3);
    expect(codeOf(r)).toBe('NotFound');
    expect(!r.ok && r.error.details['reason']).toBe('headUnavailable');
    const u = await setup({ refFetcher: { fetchRef: () => Promise.resolve(ok(undefined)) } });
    // The same PR without `checkoutRef` (a provider that has none).
    const noRef = Object.fromEntries(
      Object.entries(u.gonePr).filter(([k]) => k !== 'checkoutRef'),
    ) as unknown as HostedPullRequest;
    expect(codeOf(await u.service.checkout(u.s, noRef))).toBe('NotFound');
  });

  it('fork branch gone from the fork: the added remote is removed and the PR ref is used', async () => {
    const t = await setup({ refFetcher: { fetchRef: () => Promise.resolve(ok(undefined)) } });
    t.repo.serverBranches.set(forkUrl, {});
    const r = must(await t.service.checkout(t.s, 2));
    expect(r.startPoint).toBe('origin/pr/2');
    expect(r.addedRemote).toBe(false);
    expect(t.repo.remotes.map((x) => x.name)).toEqual(['origin']);
    expect(t.repo.calls).toContain('remote remove bob');
  });

  it('ref fetch errors pass through', async () => {
    const t = await setup({
      refFetcher: {
        fetchRef: () =>
          Promise.resolve({
            ok: false,
            error: AppError.create({ code: 'AuthFailed', message: { key: 'k', fallback: 'x' } }),
          }),
      },
    });
    expect(codeOf(await t.service.checkout(t.s, 3))).toBe('AuthFailed');
  });

  it('rollback: a failed fetch, checkout or worktree add removes the added fork remote', async () => {
    const io = AppError.create({ code: 'Io', message: { key: 'k', fallback: 'x' } });
    for (const op of ['fetch', 'checkout', 'worktree'] as const) {
      const t = await setup();
      t.repo.fail.set(op, io);
      const r = await t.service.checkout(t.s, 2, op === 'worktree' ? { mode: 'worktree' } : {});
      expect(codeOf(r)).toBe('Io');
      expect(t.repo.remotes.map((x) => x.name)).toEqual(['origin']);
      expect(t.repo.calls).toContain('remote remove bob');
      expect(t.repo.refs.some((x) => x.name.startsWith('refs/remotes/bob/'))).toBe(false);
    }
  });

  it('a refused checkout (local changes) keeps an existing remote and reports UnstagedChanges', async () => {
    const t = await setup();
    t.repo.dirty = true;
    expect(codeOf(await t.service.checkout(t.s, 1))).toBe('UnstagedChanges');
    expect(t.repo.calls).not.toContain('remote remove origin');
    expect(must(await t.service.checkout(t.s, 1, { policy: 'autostash' })).branch).toBe('feature');
  });

  it('remote add, remote list and PR lookup errors pass through', async () => {
    const l = await setup();
    const io = AppError.create({ code: 'Io', message: { key: 'k', fallback: 'x' } });
    const d = l.repo.prDeps;
    let n = 0;
    const svc = new PullRequestService({
      ...d,
      matcher: new RemoteMatcher({
        registry: l.h.registry,
        accounts: l.h.accounts,
        remotes: l.repo.deps.remoteList,
      }),
      remotes: {
        ...d.remotes,
        list: () => Promise.resolve(++n > 0 ? { ok: false as const, error: io } : ok([])),
      },
    });
    expect(codeOf(await svc.checkout(l.s, 2))).toBe('Io');
    const t = await setup();
    t.repo.fail.set(
      'add',
      AppError.create({ code: 'InvalidArgument', message: { key: 'k', fallback: 'x' } }),
    );
    expect(codeOf(await t.service.checkout(t.s, 2))).toBe('InvalidArgument');
    expect(codeOf(await t.service.checkout(t.s, 99))).toBe('NotFound');
  });

  it('worktree mode: default path next to the repo, explicit path, reuse of a tracking branch', async () => {
    const t = await setup();
    const r = must(await t.service.checkout(t.s, 1, { mode: 'worktree' }));
    expect(r.worktreePath).toBe('/work/repo-pr-1');
    expect(t.repo.calls.slice(-2)).toEqual([
      'worktree add /work/repo-pr-1 -b feature origin/feature',
      'upstream feature origin/feature',
    ]);
    const r2 = must(
      await t.service.checkout(t.s, 1, { mode: 'worktree', worktreePath: '/elsewhere/wt' }),
    );
    expect(r2.reusedBranch).toBe(true);
    expect(t.repo.calls.at(-1)).toBe('worktree add /elsewhere/wt feature');
  });

  it('a malicious head branch name from the server is refused before any git call', async () => {
    const t = await setup();
    for (const ref of ['--upload-pack=evil', 'a..b', 'x y', 'refs/../../x', '']) {
      const pr = { ...t.samePr, head: { ...t.samePr.head, ref } };
      expect(codeOf(await t.service.checkout(t.s, pr))).toBe('InvalidArgument');
    }
    expect(t.repo.calls).toEqual([]);
  });

  it('fork owners git refuses in ref names (Bitbucket DC ~user) are sanitised in the branch name', async () => {
    const t = await setup();
    const pr = {
      ...t.forkPr,
      head: { ...t.forkPr.head, repo: { ...fork, owner: '~Bob Smith' } },
    };
    const r = must(await t.service.checkout(t.s, pr));
    expect(r.branch).toBe('Bob-Smith-fix');
    expect(r.remote).toBe('Bob-Smith');
    expect(t.repo.calls).toContain('checkout Bob-Smith/fix -b Bob-Smith-fix refuse');
  });

  it('an invalid explicit branch name is refused before any git call', async () => {
    const t = await setup();
    for (const branchName of ['-x', 'a..b', 'bad name', 'x.lock']) {
      expect(codeOf(await t.service.checkout(t.s, 2, { branchName }))).toBe('InvalidArgument');
    }
    expect(t.repo.calls).toEqual([]);
    expect(t.repo.remotes.map((x) => x.name)).toEqual(['origin']);
  });

  it('worktree mode in a bare repository needs a path', async () => {
    const t = await setup();
    Object.defineProperty(t.s, 'info', { value: { ...t.s.info, worktree: null } });
    expect(codeOf(await t.service.checkout(t.s, 1, { mode: 'worktree' }))).toBe('InvalidArgument');
  });
});

describe('helpers', () => {
  it('defaultWorktreePath keeps the separator style', () => {
    expect(defaultWorktreePath('/a/b/repo/', 7)).toBe('/a/b/repo-pr-7');
    expect(defaultWorktreePath('C:\\src\\repo\\', 7)).toBe('C:\\src\\repo-pr-7');
    expect(defaultWorktreePath(null, 7)).toBeUndefined();
    expect(defaultWorktreePath('/', 7)).toBeUndefined();
  });

  it('forkRemoteName sanitises and de-duplicates', () => {
    expect(forkRemoteName('bob', new Set())).toBe('bob');
    expect(forkRemoteName('bob', new Set(['bob', 'bob-2']))).toBe('bob-3');
    expect(forkRemoteName('Grüße Ünïon/sub', new Set())).toBe('Gru-e-Union-sub');
    expect(forkRemoteName('..', new Set())).toBe('fork');
    expect(forkRemoteName('x.lock', new Set())).toBe('fork');
    expect(forkRemoteName('a..b', new Set())).toBe('a.b');
    expect(forkRemoteName('-lead', new Set())).toBe('lead');
    expect(forkRemoteName('x'.repeat(100), new Set())).toHaveLength(64);
  });
});
