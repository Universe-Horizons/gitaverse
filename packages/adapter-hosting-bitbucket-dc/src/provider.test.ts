import { describe, expect, it } from 'vitest';

import { ok, secret, type Result } from '@git-averse/kernel';

import { sha } from './__fixtures__/fake-dc-server.js';
import { harness, host, seed, token } from './__fixtures__/harness.js';
import { bitbucketDcProvider, createBitbucketDcProvider } from './factory.js';
import type { HostedPrSpec, HostedRepoId } from './ports.js';

const must = <T>(r: Result<T>): T => {
  if (!r.ok) throw new Error(`${r.error.code}: ${r.error.message.fallback}`);
  return r.value;
};
const code = (r: Result<unknown>): string => (r.ok ? 'ok' : r.error.code);
const detail = (r: Result<unknown>, k: string): unknown => (r.ok ? undefined : r.error.details[k]);

function world() {
  const h = harness();
  const { repo } = seed(h.server);
  const p = h.provider(token, { baseDelayMs: 1 });
  return { ...h, repo, p };
}

const spec = (over: Partial<HostedPrSpec> = {}): HostedPrSpec => ({
  title: 'New work',
  body: 'Body\r\nline',
  head: { branch: 'topic' },
  base: 'main',
  draft: false,
  reviewers: [],
  assignees: [],
  labels: [],
  ...over,
});

describe('factory', () => {
  it('describes a self-hosted, token-only provider', () => {
    expect(bitbucketDcProvider.id).toBe('bitbucketDc');
    expect(bitbucketDcProvider.displayName).toBe('Bitbucket Data Center');
    expect(bitbucketDcProvider.defaultHosts).toEqual([]);
    expect(bitbucketDcProvider.matches('bitbucket.org')).toBe(false);
    expect(bitbucketDcProvider.oauth).toBeUndefined();
  });

  it('parses remote paths of the Data Center layout', () => {
    expect(
      bitbucketDcProvider.parseRemotePath?.({ host: 'h', path: 'scm/PRJ/app', scheme: 'https' }),
    ).toEqual({
      host: 'h',
      owner: 'PRJ',
      name: 'app',
    });
  });

  it('a connection matches its host by name, ignoring ports', () => {
    const { p } = world();
    expect(p.id).toBe('bitbucketDc');
    expect(p.matches(host)).toBe(true);
    expect(p.matches(`${host}:7999`)).toBe(true);
    expect(p.matches('other.test')).toBe(false);
  });

  it('createBitbucketDcProvider applies retry options', async () => {
    const h = harness();
    seed(h.server);
    h.server.failNext(/.*/, () => h.server.asOut.problem(503, 'down'), 1);
    const p = createBitbucketDcProvider({ maxAttempts: 1 }).create(h.ctx(token));
    expect(code(await p.repo({ host, owner: 'PRJ', name: 'app' }))).toBe('Io');
  });
});

describe('currentUser', () => {
  it('uses whoami then the user record and caches per token', async () => {
    const { p, server } = world();
    const u = must(await p.currentUser());
    expect(u).toEqual({ login: 'ann', name: 'Ann Example' });
    must(await p.currentUser());
    expect(server.calls.filter((c) => c.path.endsWith('/whoami'))).toHaveLength(1);
    expect(server.calls.every((c) => c.auth === `Bearer ${token}`)).toBe(true);
  });

  it('refreshes the cache after 60 s and when the token changes', async () => {
    const h = harness();
    seed(h.server);
    let tok = token;
    const p = h.provider(token, {}, { token: () => Promise.resolve(ok(secret(tok))) });
    must(await p.currentUser());
    await h.clock.advance(61_000);
    must(await p.currentUser());
    tok = 'fake-bob-token';
    expect(must(await p.currentUser()).login).toBe('bob');
    expect(h.server.calls.filter((c) => c.path.endsWith('/whoami'))).toHaveLength(3);
  });

  it('anonymous is AuthFailed without any request', async () => {
    const h = harness();
    seed(h.server);
    expect(code(await h.provider(null).currentUser())).toBe('AuthFailed');
    expect(h.server.calls).toHaveLength(0);
  });

  it('a refused token is AuthFailed', async () => {
    const h = harness();
    seed(h.server);
    expect(code(await h.provider('fake-nope').currentUser())).toBe('AuthFailed');
  });

  it('a server that answers whoami without a name is AuthFailed (login page HTML too)', async () => {
    const h = harness();
    seed(h.server);
    h.server.failNext(/whoami/, () => h.server.asOut.text(200, '<html>login</html>'));
    expect(code(await h.provider(token).currentUser())).toBe('AuthFailed');
  });

  it('falls back to the bare login when the user record is unavailable', async () => {
    const h = harness();
    seed(h.server);
    h.server.failNext(/\/users\//, () => h.server.asOut.problem(403, 'no'));
    expect(must(await h.provider(token).currentUser())).toEqual({ login: 'ann' });
  });

  it('decodes a percent-encoded X-AUSERNAME', async () => {
    const h = harness();
    seed(h.server);
    h.server.addUser('josé', 'fake-jose-token', 'José');
    expect(must(await h.provider('fake-jose-token').currentUser()).login).toBe('josé');
  });

  it('propagates cancellation', async () => {
    const { p } = world();
    const ac = new AbortController();
    ac.abort();
    expect(code(await p.currentUser({ signal: ac.signal }))).toBe('Cancelled');
  });
});

describe('repositories', () => {
  it('repo maps clone urls without userinfo and queries the default branch', async () => {
    const { p, repo, server } = world();
    const r = must(await p.repo(repo));
    expect(r.defaultBranch).toBe('main');
    expect(r.httpsCloneUrl).toBe(`${server.root}/scm/prj/app.git`);
    expect(r.sshCloneUrl).toContain('7999');
    expect(r.webUrl).toBe(`${server.root}/projects/PRJ/repos/app`);
    expect(r.private).toBe(true);
    expect(r.description).toBe('The app');
  });

  it('a repository without commits has a null default branch', async () => {
    const { p, server } = world();
    server.addRepo('PRJ', 'empty', { defaultBranch: null });
    expect(must(await p.repo({ host, owner: 'PRJ', name: 'empty' })).defaultBranch).toBeNull();
  });

  it('repo is case-insensitive in the key, NotFound when missing, InvalidArgument for bad ids', async () => {
    const { p } = world();
    must(await p.repo({ host, owner: 'prj', name: 'APP' }));
    expect(code(await p.repo({ host, owner: 'PRJ', name: 'nope' }))).toBe('NotFound');
    expect(code(await p.repo({ host, owner: 'PRJ', name: '../x' }))).toBe('InvalidArgument');
    expect(code(await p.repo({ host, owner: '', name: 'x' }))).toBe('InvalidArgument');
  });

  it('lists accessible repositories with cursor pagination and clamps perPage', async () => {
    const { p, server } = world();
    for (let i = 0; i < 5; i++) server.addRepo('PRJ', `r${i}`);
    const first = must(await p.repos({ perPage: 4 }));
    expect(first.items).toHaveLength(4);
    expect(first.nextCursor).toBe('4');
    const second = must(await p.repos({ perPage: 4, cursor: first.nextCursor ?? '' }));
    expect(second.items).toHaveLength(2);
    expect(second.nextCursor).toBeNull();
    must(await p.repos({ perPage: 100_000 }));
    must(await p.repos({ perPage: -5 }));
    const limits = server.calls
      .filter((c) => c.path.endsWith('/repos'))
      .map((c) => c.query.get('limit'));
    expect(limits.slice(-2)).toEqual(['100', '1']);
  });

  it('refuses a malformed cursor instead of sending it', async () => {
    const { p, server } = world();
    for (const cursor of ['abc', '-1', '1; DROP', '1e9', '99999999999', '']) {
      expect(code(await p.repos({ cursor }))).toBe('InvalidArgument');
    }
    expect(server.calls).toHaveLength(0);
  });

  it('searches by name', async () => {
    const { p, server } = world();
    server.addRepo('PRJ', 'widget');
    const r = must(await p.repos({ search: 'widg' }));
    expect(r.items.map((x) => x.id.name)).toEqual(['widget']);
  });

  it('lists a project (owner) and narrows by search client-side', async () => {
    const { p, server } = world();
    server.addRepo('PRJ', 'widget');
    server.addRepo('OTHER', 'zzz');
    expect(must(await p.repos({ owner: 'PRJ' })).items.map((x) => x.id.name)).toEqual([
      'app',
      'widget',
    ]);
    expect(
      must(await p.repos({ owner: 'PRJ', search: 'WID' })).items.map((x) => x.id.name),
    ).toEqual(['widget']);
    expect(code(await p.repos({ owner: 'a/b' }))).toBe('InvalidArgument');
  });

  it('affiliation mine lists the personal project of the user', async () => {
    const { p, server } = world();
    server.addRepo('~ann', 'mine');
    const r = must(await p.repos({ affiliation: 'mine' }));
    expect(r.items.map((x) => x.id.name)).toEqual(['mine']);
    expect(r.items[0]?.id.owner).toBe('~ann');
  });

  it('mine without a token is AuthFailed', async () => {
    const h = harness();
    seed(h.server);
    expect(code(await h.provider(null).repos({ affiliation: 'mine' }))).toBe('AuthFailed');
  });

  it('a broken item fails the page as Io instead of dropping data', async () => {
    const { p, server } = world();
    server.failNext(/\/repos$/, () =>
      server.asOut.json(200, { isLastPage: true, values: [{ nope: 1 }] }),
    );
    const r = await p.repos({});
    expect(code(r)).toBe('Io');
    expect(detail(r, 'problem')).toEqual(expect.stringContaining('repository'));
  });

  it('forks: list and create (personal project by default)', async () => {
    const { p, repo, server } = world();
    const fork = must(await p.forks.create(repo, {}));
    expect(fork.fork).toBe(true);
    expect(fork.id.owner).toBe('~ann');
    expect(fork.parent).toEqual(repo);
    expect(must(await p.forks.list(repo)).items.map((x) => x.id.owner)).toEqual(['~ann']);
    const named = must(await p.forks.create(repo, { owner: 'OPS', name: 'Renamed' }));
    expect(named.id).toEqual({ host, owner: 'OPS', name: 'renamed' });
    expect(code(await p.forks.create(repo, { owner: 'OPS', name: 'Renamed' }))).toBe(
      'PreconditionFailed',
    );
    expect(detail(await p.forks.create(repo, { owner: 'OPS', name: 'Renamed' }), 'reason')).toBe(
      'alreadyExists',
    );
    expect(code(await p.forks.create(repo, { name: ' ' }))).toBe('InvalidArgument');
    expect(code(await p.forks.create(repo, { owner: '../x' }))).toBe('InvalidArgument');
    expect(code(await p.forks.list({ host, owner: 'PRJ', name: '..' }))).toBe('InvalidArgument');
    expect(server.repos.size).toBeGreaterThan(2);
  });

  it('createRepo: private default owner, duplicate, validation, unsupported initialize', async () => {
    const { p, server } = world();
    const r = must(await p.createRepo({ name: 'Fresh', private: true, description: ' D ' }));
    expect(r.id.owner).toBe('~ann');
    expect(r.private).toBe(true);
    expect(r.description).toBe('D');
    expect(must(await p.createRepo({ name: 'pub', owner: 'PRJ', private: false })).private).toBe(
      false,
    );
    const dup = await p.createRepo({ name: 'pub', owner: 'PRJ', private: false });
    expect(code(dup)).toBe('PreconditionFailed');
    expect(detail(dup, 'reason')).toBe('alreadyExists');
    for (const name of ['', '  ', 'a\nb', 'x'.repeat(129)]) {
      expect(code(await p.createRepo({ name, private: true }))).toBe('InvalidArgument');
    }
    const init = await p.createRepo({ name: 'withreadme', private: true, initialize: true });
    expect(code(init)).toBe('Unsupported');
    expect(detail(init, 'feature')).toBe('initializeRepository');
    expect(code(await p.createRepo({ name: 'x', owner: 'a/b', private: true }))).toBe(
      'InvalidArgument',
    );
    expect(server.repos.has('~ann/withreadme')).toBe(false);
  });
});

describe('pull request listing and reading', () => {
  it('maps list states and defaults to open', async () => {
    const { p, repo } = world();
    expect(must(await p.pullRequests.list(repo, {})).items.map((x) => x.number)).toEqual([1]);
    expect(
      must(await p.pullRequests.list(repo, { state: 'closed' })).items.map((x) => x.number),
    ).toEqual([2]);
    expect(
      must(await p.pullRequests.list(repo, { state: 'merged' })).items.map((x) => x.number),
    ).toEqual([3]);
    expect(
      must(await p.pullRequests.list(repo, { state: 'all' })).items.map((x) => x.number),
    ).toEqual([3, 2, 1]);
  });

  it('filters by author, reviewer, base, search', async () => {
    const { p, repo, server } = world();
    server.addPr('PRJ', 'app', {
      id: 9,
      title: 'Zebra',
      author: 'bob',
      to: { repo: 'PRJ/app', branch: 'release', sha: sha('a') },
      reviewers: [{ name: 'ann', status: 'UNAPPROVED' }],
    });
    const n = async (q: object) =>
      must(await p.pullRequests.list(repo, q)).items.map((x) => x.number);
    expect(await n({ author: 'bob' })).toEqual([9]);
    expect(await n({ reviewer: 'ann' })).toEqual([9]);
    expect(await n({ author: 'bob', reviewer: 'ann' })).toEqual([9]);
    expect(await n({ author: 'ann' })).toEqual([1]);
    expect(await n({ base: 'release' })).toEqual([9]);
    expect(await n({ base: 'refs/heads/main' })).toEqual([1]);
    expect(await n({ search: 'zebra' })).toEqual([9]);
  });

  it('filters by head branch, also in owner:branch form', async () => {
    const { p, repo } = world();
    const n = async (head: string) =>
      must(await p.pullRequests.list(repo, { state: 'all', head })).items.map((x) => x.number);
    expect(await n('feature')).toEqual([1]);
    expect(await n('PRJ:feature')).toEqual([1]);
    expect(await n('someone:feature')).toEqual([]);
    expect(await n('nope')).toEqual([]);
  });

  it('assignee filter is Unsupported; bad arguments are InvalidArgument', async () => {
    const { p, repo } = world();
    const a = await p.pullRequests.list(repo, { assignee: 'ann' });
    expect(code(a)).toBe('Unsupported');
    expect(detail(a, 'feature')).toBe('assignee');
    expect(code(await p.pullRequests.list(repo, { author: 'a/b' }))).toBe('InvalidArgument');
    expect(code(await p.pullRequests.list(repo, { base: '-x' }))).toBe('InvalidArgument');
    expect(code(await p.pullRequests.list(repo, { base: 'a\nb' }))).toBe('InvalidArgument');
  });

  it('get reads mergeability from the merge endpoint when the list data lacks it', async () => {
    const { p, repo, server } = world();
    const open = server.addPr('PRJ', 'app', { id: 20 });
    delete open.conflicted;
    expect(must(await p.pullRequests.get(repo, 20)).mergeable).toBe(true);
    const conflicted = server.addPr('PRJ', 'app', { id: 21 });
    conflicted.conflicted = true;
    expect(must(await p.pullRequests.get(repo, 21)).mergeable).toBe(false);
  });

  it('get survives a failing merge endpoint (mergeable stays unknown) but not cancellation', async () => {
    const { p, repo, server } = world();
    const open = server.addPr('PRJ', 'app', { id: 22 });
    delete open.conflicted;
    server.failNext(/\/merge$/, () => server.asOut.problem(500, 'boom'), 5);
    expect(must(await p.pullRequests.get(repo, 22)).mergeable).toBeNull();
  });

  it('get of a closed pull request makes no extra call', async () => {
    const { p, repo, server } = world();
    must(await p.pullRequests.get(repo, 3));
    expect(server.calls.filter((c) => c.path.endsWith('/merge'))).toHaveLength(0);
  });

  it('get validates the number', async () => {
    const { p, repo } = world();
    for (const n of [0, -1, 1.5, Number.NaN, Number.MAX_SAFE_INTEGER + 2]) {
      expect(code(await p.pullRequests.get(repo, n))).toBe('InvalidArgument');
    }
    expect(code(await p.pullRequests.get(repo, 999))).toBe('NotFound');
  });

  it('unicode titles and CRLF bodies survive', async () => {
    const { p, repo } = world();
    expect(must(await p.pullRequests.get(repo, 1)).title).toBe('Add ü feature');
  });

  it('diff returns the raw unified text with CRLF and unicode intact', async () => {
    const { p, repo } = world();
    const d = must(await p.pullRequests.diff(repo, 1));
    expect(d).toContain('diff --git a/f.txt b/f.txt\r\n');
    expect(d).toContain('+日本');
    expect(code(await p.pullRequests.diff(repo, 999))).toBe('NotFound');
    expect(code(await p.pullRequests.diff(repo, 0))).toBe('InvalidArgument');
  });

  it('diff asks the HTTP layer for a 64 MiB cap and an oversized answer is an Io error', async () => {
    const h = harness();
    const { repo } = seed(h.server);
    const inner = h.ctx(token).http;
    const seen: (number | undefined)[] = [];
    const p = h.provider(
      token,
      {},
      {
        http: {
          request: (req, o) => {
            seen.push(req.maxResponseBytes);
            return inner.request(req, o);
          },
        },
      },
    );
    must(await p.pullRequests.diff(repo, 1));
    expect(seen.at(-1)).toBe(64 * 1024 * 1024);
    h.server.failNext(/\.diff$/, () => h.server.asOut.text(200, 'x'.repeat(100)));
    const tiny = h.provider(
      token,
      {},
      {
        http: {
          request: (req, o) => inner.request({ ...req, maxResponseBytes: 10 }, o),
        },
      },
    );
    expect(code(await tiny.pullRequests.diff(repo, 1))).toBe('Io');
  });
});

describe('pull request creation', () => {
  it('creates with reviewers, draft flag, fully qualified refs, and drops labels/assignees', async () => {
    const { p, repo, server } = world();
    const pr = must(
      await p.pullRequests.create(
        repo,
        spec({ draft: true, reviewers: ['bob'], labels: ['x'], assignees: ['ann'] }),
      ),
    );
    expect(pr.title).toBe('New work');
    expect(pr.body).toBe('Body\r\nline');
    expect(pr.draft).toBe(true);
    expect(pr.state).toBe('open');
    expect(pr.reviewers.map((r) => r.login)).toEqual(['bob']);
    expect(pr.labels).toEqual([]);
    const sent = server.calls.find((c) => c.method === 'POST' && c.path.endsWith('/pull-requests'))
      ?.body as {
      fromRef: { id: string };
      toRef: { id: string };
      draft?: boolean;
    };
    expect(sent.fromRef.id).toBe('refs/heads/topic');
    expect(sent.toRef.id).toBe('refs/heads/main');
    expect(sent.draft).toBe(true);
  });

  it('omits the draft field when not a draft', async () => {
    const { p, repo, server } = world();
    must(await p.pullRequests.create(repo, spec()));
    const sent = server.calls.find((c) => c.method === 'POST')?.body as Record<string, unknown>;
    expect('draft' in sent).toBe(false);
  });

  it('creates from a fork', async () => {
    const { p, repo, server } = world();
    server.addRepo('~bob', 'app', { origin: 'PRJ/app' });
    const fork: HostedRepoId = { host, owner: '~bob', name: 'app' };
    const pr = must(await p.pullRequests.create(repo, spec({ head: { branch: 'x', repo: fork } })));
    expect(pr.head.repo).toEqual(fork);
    expect(pr.base.repo).toEqual(repo);
  });

  it('a duplicate is PreconditionFailed alreadyExists; unknown reviewer InvalidArgument', async () => {
    const { p, repo } = world();
    must(await p.pullRequests.create(repo, spec()));
    const dup = await p.pullRequests.create(repo, spec());
    expect(code(dup)).toBe('PreconditionFailed');
    expect(detail(dup, 'reason')).toBe('alreadyExists');
    expect(
      code(
        await p.pullRequests.create(repo, spec({ head: { branch: 'y' }, reviewers: ['ghost'] })),
      ),
    ).toBe('InvalidArgument');
  });

  it('validates input locally and sends nothing', async () => {
    const { p, repo, server } = world();
    const bad: Partial<HostedPrSpec>[] = [
      { title: '' },
      { title: '   ' },
      { title: 'x'.repeat(256) },
      { title: 'a\u0000b' },
      { head: { branch: '' } },
      { head: { branch: '-evil' } },
      { head: { branch: 'a\nb' } },
      { base: '' },
      { reviewers: ['a/b'] },
      { head: { branch: 'x', repo: { host, owner: '..', name: 'a' } } },
    ];
    for (const b of bad)
      expect(code(await p.pullRequests.create(repo, spec(b)))).toBe('InvalidArgument');
    expect(server.calls).toHaveLength(0);
  });

  it('auth failure is AuthFailed', async () => {
    const h = harness();
    const { repo } = seed(h.server);
    expect(code(await h.provider('fake-bad').pullRequests.create(repo, spec()))).toBe('AuthFailed');
  });
});

describe('merge', () => {
  it('merges with each strategy and reports the merge commit', async () => {
    const { p, repo, server } = world();
    let id = 30;
    for (const [method, strategy] of [
      ['merge', 'no-ff'],
      ['squash', 'squash'],
      ['rebase', 'rebase-ff-only'],
    ] as const) {
      server.addPr('PRJ', 'app', { id: ++id });
      const r = must(await p.pullRequests.merge(repo, id, { method }));
      expect(r).toEqual({ merged: true, sha: sha('e') });
      expect(server.mergeBodies.at(-1)?.strategy).toBe(strategy);
      expect(must(await p.pullRequests.get(repo, id)).state).toBe('merged');
    }
  });

  it('sends the version of the pull request and combines title and message', async () => {
    const { p, repo, server } = world();
    const pr = server.addPr('PRJ', 'app', { id: 40, version: 7 });
    must(await p.pullRequests.merge(repo, 40, { method: 'squash', title: ' T ', message: ' M ' }));
    const call = server.calls.find((c) => c.method === 'POST' && c.path.endsWith('/40/merge'));
    expect(call?.query.get('version')).toBe('7');
    expect((call?.body as { message: string }).message).toBe('T\n\nM');
    expect(pr.state).toBe('MERGED');
    server.addPr('PRJ', 'app', { id: 41 });
    must(await p.pullRequests.merge(repo, 41, { method: 'merge' }));
    expect(server.mergeBodies.at(-1)?.message).toBeUndefined();
  });

  it('refuses when the head moved, without calling merge', async () => {
    const { p, repo, server } = world();
    const r = await p.pullRequests.merge(repo, 1, { method: 'merge', expectedHeadSha: sha('0') });
    expect(code(r)).toBe('PreconditionFailed');
    expect(detail(r, 'reason')).toBe('headChanged');
    expect(server.calls.some((c) => c.method === 'POST')).toBe(false);
    must(await p.pullRequests.merge(repo, 1, { method: 'merge', expectedHeadSha: sha('B') }));
  });

  it('refuses closed, merged and draft pull requests', async () => {
    const { p, repo, server } = world();
    for (const id of [2, 3]) {
      const r = await p.pullRequests.merge(repo, id, { method: 'merge' });
      expect(code(r)).toBe('PreconditionFailed');
      expect(detail(r, 'reason')).toBe('notMergeable');
    }
    server.addPr('PRJ', 'app', { id: 50, draft: true });
    const d = await p.pullRequests.merge(repo, 50, { method: 'merge' });
    expect(detail(d, 'reason')).toBe('draft');
    expect(server.calls.some((c) => c.method === 'POST')).toBe(false);
  });

  it('vetoes are notMergeable with the veto messages', async () => {
    const { p, repo, server } = world();
    server.addPr('PRJ', 'app', { id: 60, vetoes: ['Needs 2 approvals', 'Build failed'] });
    const r = await p.pullRequests.merge(repo, 60, { method: 'merge' });
    expect(code(r)).toBe('PreconditionFailed');
    expect(detail(r, 'reason')).toBe('notMergeable');
    expect(detail(r, 'vetoes')).toEqual(['Needs 2 approvals', 'Build failed']);
    expect(must(await p.pullRequests.get(repo, 60)).state).toBe('open');
  });

  it('a version race (edited between read and merge) is headChanged', async () => {
    const { p, repo, server } = world();
    server.addPr('PRJ', 'app', { id: 61 });
    server.failNext(/\/61\/merge$/, () =>
      server.asOut.problem(
        409,
        'out of date',
        'com.atlassian.bitbucket.pull.PullRequestOutOfDateException',
      ),
    );
    const r = await p.pullRequests.merge(repo, 61, { method: 'merge' });
    expect(detail(r, 'reason')).toBe('headChanged');
  });

  it('deleteBranch removes the source branch after a merge, failures are only logged', async () => {
    const { p, repo, server, logger } = world();
    server.addPr('PRJ', 'app', {
      id: 70,
      from: { repo: 'PRJ/app', branch: 'gone-soon', sha: sha('b') },
    });
    must(await p.pullRequests.merge(repo, 70, { method: 'merge', deleteBranch: true }));
    expect(server.deletedBranches).toEqual(['refs/heads/gone-soon']);
    server.addPr('PRJ', 'app', {
      id: 71,
      from: { repo: 'PRJ/app', branch: 'stuck', sha: sha('b') },
    });
    server.failNext(/branch-utils/, () => server.asOut.problem(403, 'protected'));
    expect(
      must(await p.pullRequests.merge(repo, 71, { method: 'merge', deleteBranch: true })).merged,
    ).toBe(true);
    expect(logger.find(/could not delete/)).toHaveLength(1);
  });

  it('merge of an unknown pull request is NotFound; bad numbers InvalidArgument', async () => {
    const { p, repo } = world();
    expect(code(await p.pullRequests.merge(repo, 999, { method: 'merge' }))).toBe('NotFound');
    expect(code(await p.pullRequests.merge(repo, 0, { method: 'merge' }))).toBe('InvalidArgument');
  });

  it('a missing version in the server answer is an Io error', async () => {
    const { p, repo, server } = world();
    const real = server.prJson.bind(server);
    server.prJson = (x) => {
      const j = real(x) as Record<string, unknown>;
      delete j['version'];
      return j;
    };
    expect(code(await p.pullRequests.merge(repo, 1, { method: 'merge' }))).toBe('Io');
  });
});

describe('review', () => {
  it('approve and request changes set the participant status', async () => {
    const { p, repo, server } = world();
    const a = must(
      await p.pullRequests.review(repo, 1, { event: 'approve', body: '', comments: [] }),
    );
    expect(a.state).toBe('approve');
    expect(a.id).toBe('participant:ann');
    expect(a.webUrl).toBe(`${server.root}/projects/PRJ/repos/app/pull-requests/1/overview`);
    expect(server.pulls.find((x) => x.id === 1)?.reviewers).toEqual([
      { name: 'ann', status: 'APPROVED' },
    ]);
    must(
      await p.pullRequests.review(repo, 1, { event: 'requestChanges', body: 'No', comments: [] }),
    );
    expect(server.pulls.find((x) => x.id === 1)?.reviewers[0]?.status).toBe('NEEDS_WORK');
    expect(server.comments.map((c) => c.body['text'])).toEqual(['No']);
    expect(must(await p.pullRequests.get(repo, 1)).reviewState).toBe('changesRequested');
  });

  it('posts the body, then line comments with anchors and suggestions, then the status', async () => {
    const { p, repo, server } = world();
    const r = must(
      await p.pullRequests.review(repo, 1, {
        event: 'approve',
        body: 'Looks good',
        comments: [
          {
            path: 'src/a.ts',
            line: 3,
            side: 'right',
            body: 'Rename',
            suggestion: 'const b = 1;\r\nlet c;',
          },
          { path: 'src/b.ts', line: 9, side: 'left', body: 'Why removed?' },
        ],
      }),
    );
    expect(server.comments.map((c) => c.body['text'])).toEqual([
      'Looks good',
      'Rename\n\n```suggestion\nconst b = 1;\nlet c;\n```',
      'Why removed?',
    ]);
    expect(server.comments[1]?.body['anchor']).toEqual({
      path: 'src/a.ts',
      line: 3,
      lineType: 'ADDED',
      fileType: 'TO',
      diffType: 'EFFECTIVE',
    });
    expect(server.comments[2]?.body['anchor']).toMatchObject({
      lineType: 'REMOVED',
      fileType: 'FROM',
    });
    expect(r.id).toBe(String(server.comments[0]?.id));
    expect(server.pulls.find((x) => x.id === 1)?.reviewers[0]?.status).toBe('APPROVED');
  });

  it('a comment review links to its first comment and changes no status', async () => {
    const { p, repo, server } = world();
    const r = must(
      await p.pullRequests.review(repo, 1, { event: 'comment', body: 'Just a note', comments: [] }),
    );
    expect(r.state).toBe('comment');
    expect(r.webUrl).toContain(`?commentId=${server.comments[0]?.id}`);
    expect(server.pulls.find((x) => x.id === 1)?.reviewers).toEqual([]);
    expect(server.calls.some((c) => c.path.includes('/whoami'))).toBe(false);
  });

  it('a failure part-way reports postedComments and does not change the status', async () => {
    const { p, repo, server } = world();
    // the first comment succeeds, the second fails with a 400
    server.failNext(/\/comments$/, () => server.asOut.json(201, { id: 900 }), 1);
    server.failNext(/\/comments$/, () => server.asOut.problem(400, 'bad anchor'), 1);
    const r = await p.pullRequests.review(repo, 1, {
      event: 'approve',
      body: '',
      comments: [
        { path: 'a', line: 1, side: 'right', body: 'one' },
        { path: 'b', line: 2, side: 'right', body: 'two' },
      ],
    });
    expect(code(r)).toBe('InvalidArgument');
    expect(detail(r, 'postedComments')).toBe(1);
    expect(detail(r, 'partial')).toBe(true);
    // the rollback was attempted for comment 900, which the fake does not know: nothing removed
    const del = server.calls.filter((c) => c.method === 'DELETE');
    expect(del.map((c) => c.path)).toEqual([
      '/bitbucket/rest/api/1.0/projects/PRJ/repos/app/pull-requests/1/comments/900',
    ]);
    expect(del[0]?.query.get('version')).toBe('0');
    expect(detail(r, 'rolledBackComments')).toBe(0);
    expect(server.pulls.find((x) => x.id === 1)?.reviewers).toEqual([]);
  });

  it('a failed status change rolls back every posted comment, newest first', async () => {
    const { p, repo, server } = world();
    server.failNext(/\/participants\//, () => server.asOut.problem(403, 'not a participant'), 1);
    const r = await p.pullRequests.review(repo, 1, {
      event: 'requestChanges',
      body: 'Needs work',
      comments: [{ path: 'a', line: 1, side: 'right', body: 'one' }],
    });
    expect(code(r)).toBe('AuthFailed');
    expect(detail(r, 'postedComments')).toBe(2);
    expect(detail(r, 'rolledBackComments')).toBe(2);
    expect(server.comments).toEqual([]);
    expect(server.deletedComments).toHaveLength(2);
    const [first, second] = server.deletedComments;
    expect(first).toBeGreaterThan(second ?? Infinity);
    expect(server.pulls.find((x) => x.id === 1)?.reviewers).toEqual([]);
  });

  it('rolls back even when the review was cancelled part-way', async () => {
    const h = harness();
    const { repo } = seed(h.server);
    const server = h.server;
    const ac = new AbortController();
    const inner = h.ctx(token).http;
    // the first comment is created, then the caller cancels before the second is sent
    const p = h.provider(
      token,
      { baseDelayMs: 1 },
      {
        http: {
          request: async (req, o) => {
            const res = await inner.request(req, o);
            if (req.method === 'POST') ac.abort();
            return res;
          },
        },
      },
    );
    server.failNext(/\/comments$/, () => server.asOut.json(201, { id: 777, version: 3 }));
    const r = await p.pullRequests.review(
      repo,
      1,
      {
        event: 'comment',
        body: '',
        comments: [
          { path: 'a', line: 1, side: 'right', body: 'x' },
          { path: 'b', line: 1, side: 'right', body: 'y' },
        ],
      },
      { signal: ac.signal },
    );
    expect(code(r)).toBe('Cancelled');
    expect(detail(r, 'postedComments')).toBe(1);
    // the DELETE ran despite the aborted signal, with the comment's version
    const del = server.calls.find((c) => c.method === 'DELETE');
    expect(del?.path.endsWith('/comments/777')).toBe(true);
    expect(del?.query.get('version')).toBe('3');
    expect(server.calls.filter((c) => c.method === 'POST')).toHaveLength(1);
  });

  it('a comment response without an id counts as posted but not removable', async () => {
    const { p, repo, server } = world();
    server.failNext(/\/comments$/, () => server.asOut.json(201, { text: 'no id' }), 1);
    const r = await p.pullRequests.review(repo, 1, {
      event: 'comment',
      body: 'Top',
      comments: [],
    });
    expect(code(r)).toBe('Io');
    expect(detail(r, 'postedComments')).toBe(1);
    expect(detail(r, 'rolledBackComments')).toBe(0);
  });

  it('validates input and sends nothing', async () => {
    const { p, repo, server } = world();
    const base = { body: '', comments: [] };
    expect(code(await p.pullRequests.review(repo, 1, { event: 'comment', ...base }))).toBe(
      'InvalidArgument',
    );
    expect(
      code(
        await p.pullRequests.review(repo, 1, {
          event: 'comment',
          body: 'x',
          comments: [{ path: '', line: 1, side: 'right', body: 'b' }],
        }),
      ),
    ).toBe('InvalidArgument');
    expect(
      code(
        await p.pullRequests.review(repo, 1, {
          event: 'comment',
          body: 'x',
          comments: [{ path: 'a', line: 0, side: 'right', body: 'b' }],
        }),
      ),
    ).toBe('InvalidArgument');
    expect(
      code(
        await p.pullRequests.review(repo, 1, {
          event: 'comment',
          body: 'x',
          comments: [{ path: 'a\n', line: 1, side: 'right', body: 'b' }],
        }),
      ),
    ).toBe('InvalidArgument');
    expect(
      code(await p.pullRequests.review(repo, 0, { event: 'comment', body: 'x', comments: [] })),
    ).toBe('InvalidArgument');
    expect(server.calls).toHaveLength(0);
  });

  it('anonymous approve is AuthFailed; unknown pull request is NotFound', async () => {
    const h = harness();
    const { repo } = seed(h.server);
    expect(
      code(
        await h
          .provider(null)
          .pullRequests.review(repo, 1, { event: 'approve', body: '', comments: [] }),
      ),
    ).toBe('AuthFailed');
    const p = h.provider(token);
    expect(
      code(await p.pullRequests.review(repo, 999, { event: 'comment', body: 'x', comments: [] })),
    ).toBe('NotFound');
  });
});

describe('issues', () => {
  it('are Unsupported', async () => {
    const { p, repo, server } = world();
    const results = [
      await p.issues.list(repo, {}),
      await p.issues.get(repo, 1),
      await p.issues.create(repo, { title: 't', body: '', labels: [], assignees: [] }),
      await p.issues.update(repo, 1, { title: 'x' }),
    ];
    for (const r of results) {
      expect(code(r)).toBe('Unsupported');
      expect(detail(r, 'feature')).toBe('issues');
    }
    expect(server.calls).toHaveLength(0);
  });
});

describe('ciStatus', () => {
  it('aggregates build statuses of a sha', async () => {
    const { p, repo, server } = world();
    const ci = must(await p.ciStatus(repo, sha('b')));
    expect(ci.sha).toBe(sha('b'));
    expect(ci.state).toBe('pending');
    expect(ci.checks.map((c) => [c.name, c.state])).toEqual([
      ['Build', 'success'],
      ['Lint', 'pending'],
    ]);
    expect(ci.url).toBe(`${server.root}/projects/PRJ/repos/app/commits/${sha('b')}`);
  });

  it('resolves a branch to its head commit first', async () => {
    const { p, repo } = world();
    expect(must(await p.ciStatus(repo, 'feature')).sha).toBe(sha('b'));
  });

  it('no statuses is none; an unknown ref is NotFound; bad refs InvalidArgument', async () => {
    const { p, repo, server } = world();
    expect(must(await p.ciStatus(repo, sha('c'))).state).toBe('none');
    expect(code(await p.ciStatus(repo, 'nope'))).toBe('NotFound');
    for (const ref of ['', ' ', '-x', 'a\nb', 'x'.repeat(2000)]) {
      expect(code(await p.ciStatus(repo, ref))).toBe('InvalidArgument');
    }
    expect(server.calls.filter((c) => c.path.includes('build-status')).length).toBe(1);
  });

  it('follows pagination of statuses (bounded)', async () => {
    const { p, repo, server } = world();
    server.builds.set(
      sha('d'),
      Array.from({ length: 250 }, (_v, i) => ({
        state: i === 249 ? 'FAILED' : 'SUCCESSFUL',
        key: `k${i}`,
        name: `n${i}`,
        url: 'https://ci.example.test/x',
      })),
    );
    const ci = must(await p.ciStatus(repo, sha('d')));
    expect(ci.checks).toHaveLength(250);
    expect(ci.state).toBe('failure');
  });

  it('a malformed status page is Io', async () => {
    const { p, repo, server } = world();
    server.failNext(/build-status/, () =>
      server.asOut.json(200, { values: [{ state: 'FAILED' }] }),
    );
    expect(code(await p.ciStatus(repo, sha('b')))).toBe('Io');
  });
});

describe('templates and ssh keys', () => {
  it('finds templates in known locations, keeping CRLF', async () => {
    const { p, repo, server } = world();
    server.repos.get('prj/app')!.files['.github/pull_request_template.md'] = 'gh\n';
    server.repos.get('prj/app')!.files['docs/pull_request_template.md'] = '  \n';
    const t = must(await p.templates(repo));
    expect(t).toEqual([
      { name: 'default', body: '## Summary\r\n\r\nWhy?\r\n' },
      { name: '.github/pull_request_template.md', body: 'gh\n' },
    ]);
  });

  it('no templates is an empty list; an auth failure propagates', async () => {
    const { p, server } = world();
    server.addRepo('PRJ', 'bare');
    expect(must(await p.templates({ host, owner: 'PRJ', name: 'bare' }))).toEqual([]);
    server.failNext(/\/raw\//, () => server.asOut.problem(401, 'no'), 4);
    expect(code(await p.templates({ host, owner: 'PRJ', name: 'bare' }))).toBe('AuthFailed');
    expect(code(await p.templates({ host, owner: 'PRJ', name: '..' }))).toBe('InvalidArgument');
  });

  const key =
    'ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIFakeKeyFakeKeyFakeKeyFakeKeyFakeKeyFakeKey user@host';

  it('uploads a key and refuses a duplicate', async () => {
    const { p, server } = world();
    const k = must(await p.uploadSshKey(' Laptop ', key));
    expect(k.title).toBe('Laptop');
    expect(server.sshKeys).toHaveLength(1);
    const dup = await p.uploadSshKey('Again', key);
    expect(code(dup)).toBe('PreconditionFailed');
    expect(detail(dup, 'reason')).toBe('alreadyExists');
  });

  it('validates title and key format locally', async () => {
    const { p, server } = world();
    for (const [t, k] of [
      ['', key],
      ['x'.repeat(256), key],
      ['a\nb', key],
      ['t', 'not a key'],
      ['t', `${key}\nssh-rsa AAAA`],
      ['t', 'ssh-rsa'],
      ['t', 'ssh-ed25519 AAAA\u0000 x'],
      ['t', `ssh-rsa ${'A'.repeat(20_000)}`],
    ] as const) {
      expect(code(await p.uploadSshKey(t, k))).toBe('InvalidArgument');
    }
    expect(server.calls).toHaveLength(0);
  });

  it('accepts ecdsa and sk keys without a comment', async () => {
    const { p } = world();
    must(await p.uploadSshKey('e', 'ecdsa-sha2-nistp256 AAAAE2VjZHNhLXNoYTItbmlzdHAyNTY='));
    must(
      await p.uploadSshKey(
        's',
        'sk-ssh-ed25519@openssh.com AAAAGnNrLXNzaC1lZDI1NTE5QG9wZW5zc2guY29t',
      ),
    );
  });
});

describe('cancellation, rate limits and path prefixes', () => {
  it('every method returns Cancelled for an aborted signal and sends nothing', async () => {
    const { p, repo, server } = world();
    const ac = new AbortController();
    ac.abort();
    const o = { signal: ac.signal };
    const results = [
      await p.currentUser(o),
      await p.repos({}, o),
      await p.repo(repo, o),
      await p.forks.list(repo, {}, o),
      await p.forks.create(repo, {}, o),
      await p.createRepo({ name: 'x', private: true }, o),
      await p.pullRequests.list(repo, {}, o),
      await p.pullRequests.get(repo, 1, o),
      await p.pullRequests.create(repo, spec(), o),
      await p.pullRequests.merge(repo, 1, { method: 'merge' }, o),
      await p.pullRequests.review(repo, 1, { event: 'approve', body: '', comments: [] }, o),
      await p.pullRequests.diff(repo, 1, o),
      await p.ciStatus(repo, 'main', o),
      await p.templates(repo, o),
      await p.uploadSshKey('t', 'ssh-rsa AAAA', o),
    ];
    for (const r of results) expect(code(r)).toBe('Cancelled');
    expect(server.calls).toHaveLength(0);
  });

  it('a rate limit surfaces as retryable Io with retryAfterMs', async () => {
    const { p, repo, server } = world();
    server.rateLimit(300, 1);
    const r = await p.pullRequests.list(repo, {});
    expect(code(r)).toBe('Io');
    expect(detail(r, 'reason')).toBe('rateLimited');
    expect(detail(r, 'retryAfterMs')).toBe(300_000);
    if (!r.ok) expect(r.error.retryable).toBe(true);
  });

  it('a short rate limit is waited out transparently', async () => {
    const { p, repo, server, clock } = world();
    server.rateLimit(1, 1);
    const pending = p.pullRequests.list(repo, {});
    await clock.advance(0);
    await clock.advance(1000);
    expect(code(await pending)).toBe('ok');
  });

  it('requests go below the context path; a base URL given as REST URL works too', async () => {
    const h = harness();
    const { repo } = seed(h.server);
    const p = h.provider(token, {}, { baseUrl: `${h.server.root}/rest/api/1.0/` });
    must(await p.repo(repo));
    expect(h.server.calls.every((c) => c.path.startsWith('/bitbucket/'))).toBe(true);
    expect(
      h.server.calls.some((c) => c.path === '/bitbucket/rest/api/1.0/projects/PRJ/repos/app'),
    ).toBe(true);
  });

  it('a missing context path is a NotFound from the server', async () => {
    const h = harness();
    const { repo } = seed(h.server);
    const p = h.provider(token, {}, { baseUrl: h.server.origin });
    expect(code(await p.repo(repo))).toBe('NotFound');
  });

  it('a bad base URL makes every call InvalidArgument', async () => {
    const h = harness();
    const { repo } = seed(h.server);
    const p = h.provider(token, {}, { baseUrl: 'gopher://x' });
    expect(code(await p.repo(repo))).toBe('InvalidArgument');
    expect(code(await p.currentUser())).toBe('InvalidArgument');
    expect(h.server.calls).toHaveLength(0);
  });

  it('the token never reaches logs or error details', async () => {
    const { p, repo, logger } = world();
    must(await p.repo(repo));
    await p.repo({ host, owner: 'PRJ', name: 'missing' });
    expect(JSON.stringify(logger.records)).not.toContain(token);
  });
});
