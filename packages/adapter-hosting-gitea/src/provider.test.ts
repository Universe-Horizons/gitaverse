import { describe, expect, it } from 'vitest';

import { makeRig, goodToken, host } from './__fixtures__/harness.js';
import { bodyOf, code, fail, reason, val } from './__fixtures__/helpers.js';
import type { HostedRepoId } from './hosting-port.js';

const repoId = (owner = 'acme', name = 'app'): HostedRepoId => ({ host, owner, name });

function seeded() {
  const rig = makeRig();
  const repo = rig.world.addRepo('acme', 'app', { description: 'The app' });
  return { ...rig, repo };
}

const prSpec = {
  title: 'Add things',
  body: 'Body',
  head: { branch: 'topic' },
  base: 'main',
  draft: false,
  reviewers: [] as string[],
  assignees: [] as string[],
  labels: [] as string[],
};

describe('GiteaProvider identity', () => {
  it('matches its host and the host of the base URL, case-insensitively', () => {
    const { connect } = makeRig();
    const p = connect(null, 'https://Code.Example.org/gitea');
    expect(p.id).toBe('gitea');
    expect(p.matches(host.toUpperCase())).toBe(true);
    expect(p.matches('code.example.org')).toBe(true);
    expect(p.matches('other.example')).toBe(false);
  });

  it('an invalid base URL fails requests with InvalidArgument and never touches the network', async () => {
    const { connect, http } = makeRig();
    const p = connect('t', 'ftp://x');
    expect(code(await p.repo(repoId()))).toBe('InvalidArgument');
    expect(http.requests).toHaveLength(0);
  });
});

describe('users and repositories', () => {
  it('currentUser maps login, full name and avatar and sends the token as a Secret header', async () => {
    const { provider, http } = seeded();
    const u = val(await provider.currentUser());
    expect(u).toEqual({
      login: 'ann',
      name: 'Ann Example',
      avatarUrl: 'https://git.example.test/avatars/ann',
    });
    expect(http.requests[0]?.headers?.['authorization']).toBe(`token ${goodToken}`);
    expect(http.requests[0]?.url).toBe('https://git.example.test/api/v1/user');
  });

  it('anonymous currentUser is AuthFailed without a request; a refused token is AuthFailed', async () => {
    const { connect, http } = seeded();
    expect(code(await connect(null).currentUser())).toBe('AuthFailed');
    expect(http.requests).toHaveLength(0);
    expect(code(await connect('fake-wrong').currentUser())).toBe('AuthFailed');
  });

  it('repo maps clone URLs, private flag and the parent of a fork', async () => {
    const { provider, world, repo } = seeded();
    const fork = world.addRepo('ann', 'app', { parent: 'acme/app' });
    expect(repo.private).toBe(false);
    const r = val(await provider.repo(repoId('ann')));
    expect(r.fork).toBe(true);
    expect(r.parent).toEqual(repoId('acme'));
    expect(r.httpsCloneUrl).toBe('https://git.example.test/ann/app.git');
    expect(r.sshCloneUrl).toBe('git@git.example.test:ann/app.git');
    expect(r.defaultBranch).toBe('main');
    expect(r.updatedAt).toBe(1709287200);
    expect(fork.name).toBe('app');
  });

  it('a private repository is NotFound for anonymous callers (as on the server)', async () => {
    const { connect, world } = seeded();
    world.addRepo('acme', 'secret', { private: true });
    expect(code(await connect(null).repo(repoId('acme', 'secret')))).toBe('NotFound');
  });

  it('rejects owners and names that could escape the URL path', async () => {
    const { provider, http } = seeded();
    for (const bad of [
      { host, owner: '..', name: 'app' },
      { host, owner: 'a/b', name: 'app' },
      { host, owner: 'acme', name: '../../admin' },
      { host, owner: 'acme', name: 'app?x=1' },
      { host, owner: 'acme', name: 'a b' },
      { host, owner: '', name: 'app' },
    ])
      expect(code(await provider.repo(bad))).toBe('InvalidArgument');
    expect(http.requests).toHaveLength(0);
  });

  it('repos lists the repositories of the user, paginating with an opaque cursor', async () => {
    const { provider, world } = makeRig();
    for (let i = 0; i < 5; i++) world.addRepo('ann', `r${i}`);
    world.addRepo('acme', 'public-org-repo');
    const p1 = val(await provider.repos({ perPage: 2 }));
    expect(p1.items).toHaveLength(2);
    expect(p1.nextCursor).toBe('2');
    const seen = new Set(p1.items.map((r) => r.id.name));
    let cursor = p1.nextCursor;
    while (cursor !== null) {
      const page = val(await provider.repos({ perPage: 2, cursor }));
      for (const r of page.items) {
        expect(seen.has(r.id.name)).toBe(false);
        seen.add(r.id.name);
      }
      cursor = page.nextCursor;
    }
    expect(seen.size).toBe(6);
  });

  it('repos "mine" keeps only repositories owned by the user', async () => {
    const { provider, world } = makeRig();
    world.addRepo('ann', 'mine1');
    world.addRepo('acme', 'theirs');
    const page = val(await provider.repos({ affiliation: 'mine' }));
    expect(page.items.map((r) => r.id.name)).toEqual(['mine1']);
  });

  it('repos by owner uses the organisation endpoint and falls back to the user endpoint', async () => {
    const { provider, world, http } = makeRig();
    world.addRepo('acme', 'one');
    world.addRepo('ann', 'two');
    expect(val(await provider.repos({ owner: 'acme' })).items.map((r) => r.id.name)).toEqual([
      'one',
    ]);
    expect(val(await provider.repos({ owner: 'ann' })).items.map((r) => r.id.name)).toEqual([
      'two',
    ]);
    expect(http.requests.map((r) => new URL(r.url).pathname)).toContain('/api/v1/users/ann/repos');
    expect(code(await provider.repos({ owner: 'nobody' }))).toBe('NotFound');
  });

  it('repos search uses the search endpoint (works anonymously) and filters by text', async () => {
    const { connect, world } = makeRig();
    world.addRepo('acme', 'widget', { description: 'Blue things' });
    world.addRepo('acme', 'gadget');
    const anon = connect(null);
    const res = val(await anon.repos({ search: 'WIDGET' }));
    expect(res.items.map((r) => r.id.name)).toEqual(['widget']);
    const byDesc = val(await anon.repos({ search: 'blue', owner: 'acme' }));
    expect(byDesc.items.map((r) => r.id.name)).toEqual(['widget']);
  });

  it('repos without credentials is AuthFailed', async () => {
    const { connect } = makeRig();
    expect(code(await connect(null).repos({}))).toBe('AuthFailed');
  });

  it('an invalid cursor or owner is InvalidArgument', async () => {
    const { provider } = seeded();
    expect(code(await provider.repos({ cursor: 'abc' }))).toBe('InvalidArgument');
    expect(code(await provider.repos({ cursor: '0' }))).toBe('InvalidArgument');
    expect(code(await provider.repos({ owner: 'a/b' }))).toBe('InvalidArgument');
  });

  it('clamps perPage to the 1..100 range sent to the server', async () => {
    const { provider, http } = seeded();
    await provider.repos({ perPage: 1000 });
    await provider.repos({ perPage: 0 });
    const limits = http.requests.map((r) => new URL(r.url).searchParams.get('limit'));
    expect(limits).toEqual(['100', '1']);
  });

  it('createRepo in the user namespace, in an organisation, and refuses duplicates', async () => {
    const { provider, world } = makeRig();
    world.addUser('acme', 'x');
    const mine = val(
      await provider.createRepo({ name: 'new', private: true, description: 'd', initialize: true }),
    );
    expect(mine.id.owner).toBe('ann');
    expect(mine.private).toBe(true);
    expect(mine.description).toBe('d');
    const own = val(await provider.createRepo({ name: 'other', owner: 'ann', private: false }));
    expect(own.id.owner).toBe('ann');
    expect(code(await provider.createRepo({ name: 'new', private: false }))).toBe(
      'PreconditionFailed',
    );
    expect(reason(await provider.createRepo({ name: 'new', private: false }))).toBe(
      'alreadyExists',
    );
    expect(code(await provider.createRepo({ name: 'x y', private: false }))).toBe(
      'InvalidArgument',
    );
    expect(code(await provider.createRepo({ name: 'n', owner: 'ghost-org', private: false }))).toBe(
      'NotFound',
    );
  });

  it('createRepo sends auto_init and readme only when initialising', async () => {
    const { provider, http } = makeRig();
    await provider.createRepo({ name: 'a', private: false });
    await provider.createRepo({ name: 'b', private: false, initialize: true });
    const bodies = http.requests.map((r) => bodyOf(r));
    expect(bodies[0]).toMatchObject({ auto_init: false });
    expect(bodies[0]).not.toHaveProperty('readme');
    expect(bodies[1]).toMatchObject({ auto_init: true, readme: 'Default' });
  });

  it('forks: list, create (user and organisation namespace), duplicate is alreadyExists', async () => {
    const { provider, world } = seeded();
    world.addUser('acme-org', 'y');
    const f = val(await provider.forks.create(repoId(), {}));
    expect(f.id).toEqual(repoId('ann'));
    expect(f.parent).toEqual(repoId());
    expect(reason(await provider.forks.create(repoId(), {}))).toBe('alreadyExists');
    const named = val(await provider.forks.create(repoId(), { owner: 'bob', name: 'copy' }));
    expect(named.id).toEqual(repoId('bob', 'copy'));
    const list = val(await provider.forks.list(repoId()));
    expect(list.items.map((r) => r.id.owner).sort()).toEqual(['ann', 'bob']);
    expect(code(await provider.forks.create(repoId(), { name: '../x' }))).toBe('InvalidArgument');
  });
});

describe('pull requests: list and get', () => {
  it('lists open pull requests newest first with mapped sides', async () => {
    const { provider, world, repo } = seeded();
    world.addPull(repo, { number: 1, title: 'one' });
    world.addPull(repo, { number: 2, title: 'two' });
    world.addPull(repo, { number: 3, title: 'closed', state: 'closed' });
    world.addPull(repo, {
      number: 4,
      title: 'merged',
      state: 'closed',
      merged: true,
      merged_at: '2024-04-01T00:00:00Z',
    });
    const open = val(await provider.pullRequests.list(repoId(), {}));
    expect(open.items.map((p) => p.number)).toEqual([2, 1]);
    const p = open.items[0];
    expect(p?.state).toBe('open');
    expect(p?.checkoutRef).toBe('refs/pull/2/head');
    expect(p?.base.ref).toBe('main');
    expect(p?.head.cloneUrl).toBe('https://git.example.test/acme/app.git');
    expect(p?.head.repo).toEqual(repoId());
    expect(p?.createdAt).toBe(1709287200);
  });

  it('state filters: closed excludes merged, merged includes only merged, all lists everything', async () => {
    const { provider, world, repo } = seeded();
    world.addPull(repo, { number: 1 });
    world.addPull(repo, { number: 3, state: 'closed' });
    world.addPull(repo, {
      number: 4,
      state: 'closed',
      merged: true,
      merged_at: '2024-04-01T00:00:00Z',
    });
    const nums = async (state: 'open' | 'closed' | 'merged' | 'all'): Promise<number[]> =>
      val(await provider.pullRequests.list(repoId(), { state }))
        .items.map((p) => p.number)
        .sort();
    expect(await nums('closed')).toEqual([3]);
    expect(await nums('merged')).toEqual([4]);
    expect(await nums('all')).toEqual([1, 3, 4]);
    expect(
      val(await provider.pullRequests.list(repoId(), { state: 'merged' })).items[0]?.mergedAt,
    ).toBe(1711929600);
  });

  it('filters by author, assignee, reviewer, head, base and text', async () => {
    const { provider, world, repo } = seeded();
    world.addPull(repo, {
      number: 1,
      user: 'ann',
      title: 'Fix parser',
      assignees: ['bob'],
      reviewers: ['bob'],
      head: { ref: 'fix-parser' },
    });
    world.addPull(repo, {
      number: 2,
      user: 'bob',
      title: 'Docs',
      body: 'typo in README',
      head: { ref: 'docs' },
    });
    const q = async (query: object): Promise<number[]> =>
      val(await provider.pullRequests.list(repoId(), query)).items.map((p) => p.number);
    expect(await q({ author: 'BOB' })).toEqual([2]);
    expect(await q({ assignee: 'bob' })).toEqual([1]);
    expect(await q({ reviewer: 'bob' })).toEqual([1]);
    expect(await q({ head: 'docs' })).toEqual([2]);
    expect(await q({ head: 'acme:docs' })).toEqual([2]);
    expect(await q({ head: 'zed:docs' })).toEqual([]);
    expect(await q({ base: 'main' })).toEqual([2, 1]);
    expect(await q({ base: 'develop' })).toEqual([]);
    expect(await q({ search: 'README' })).toEqual([2]);
    expect(await q({ search: 'parser' })).toEqual([1]);
  });

  it('rejects filter values that are not safe names', async () => {
    const { provider, http } = seeded();
    for (const q of [
      { author: 'a b' },
      { assignee: 'x&y=1' },
      { reviewer: '../x' },
      { head: 'bad branch' },
      { head: 'o/x:branch' },
      { base: 'a..b' },
    ])
      expect(code(await provider.pullRequests.list(repoId(), q))).toBe('InvalidArgument');
    expect(http.requests).toHaveLength(0);
  });

  it('paginates through every pull request without overlap', async () => {
    const { provider, world, repo } = seeded();
    for (let i = 1; i <= 7; i++) world.addPull(repo, { number: i });
    const all: number[] = [];
    let cursor: string | undefined;
    for (;;) {
      const page = val(
        await provider.pullRequests.list(repoId(), {
          state: 'all',
          perPage: 3,
          ...(cursor === undefined ? {} : { cursor }),
        }),
      );
      all.push(...page.items.map((p) => p.number));
      if (page.nextCursor === null) break;
      cursor = page.nextCursor;
    }
    expect(all.sort((a, b) => a - b)).toEqual([1, 2, 3, 4, 5, 6, 7]);
  });

  it('falls back to X-Total-Count when the server sends no Link header', async () => {
    const { provider, world, repo, http } = seeded();
    for (let i = 1; i <= 4; i++) world.addPull(repo, { number: i });
    http.route(/\/pulls\?/, (req) => {
      const r = world.handle(req);
      const headers = { ...r.headers };
      delete headers['link'];
      return { status: r.status, headers, body: r.body ?? '' };
    });
    const page = val(await provider.pullRequests.list(repoId(), { perPage: 2 }));
    expect(page.nextCursor).toBe('2');
    const last = val(await provider.pullRequests.list(repoId(), { perPage: 2, cursor: '2' }));
    expect(last.nextCursor).toBeNull();
  });

  it('maps WIP titles to drafts and strips the prefix', async () => {
    const { provider, world, repo } = seeded();
    world.addPull(repo, { number: 1, title: 'WIP: half done' });
    world.addPull(repo, { number: 2, title: '[wip] other' });
    world.addPull(repo, { number: 3, title: 'WIPING the floor' });
    const items = val(await provider.pullRequests.list(repoId(), { state: 'all' })).items;
    const by = (n: number) => items.find((p) => p.number === n);
    expect(by(1)).toMatchObject({ draft: true, title: 'half done' });
    expect(by(2)).toMatchObject({ draft: true, title: 'other' });
    expect(by(3)).toMatchObject({ draft: false, title: 'WIPING the floor' });
  });

  it('get derives reviewState from the latest decisive review of each reviewer', async () => {
    const { provider, world, repo } = seeded();
    world.addPull(repo, {
      number: 1,
      reviews: [
        { id: 1, state: 'REQUEST_CHANGES', user: 'bob', dismissed: false },
        { id: 2, state: 'APPROVED', user: 'bob', dismissed: false },
      ],
    });
    world.addPull(repo, {
      number: 2,
      reviews: [
        { id: 1, state: 'APPROVED', user: 'bob', dismissed: false },
        { id: 2, state: 'REQUEST_CHANGES', user: 'ann', dismissed: false },
      ],
    });
    world.addPull(repo, { number: 3, reviewers: ['bob'] });
    world.addPull(repo, { number: 4 });
    const state = async (n: number) =>
      val(await provider.pullRequests.get(repoId(), n)).reviewState;
    expect(await state(1)).toBe('approved');
    expect(await state(2)).toBe('changesRequested');
    expect(await state(3)).toBe('reviewRequired');
    expect(await state(4)).toBe('none');
  });

  it('get keeps the pull request when the review list fails (and reports cancellation)', async () => {
    const { provider, world, repo, logger } = seeded();
    world.addPull(repo, { number: 1 });
    world.failPaths.push({ match: /GET .*\/reviews$/, status: 500, times: 5 });
    const pr = val(await provider.pullRequests.get(repoId(), 1));
    expect(pr.reviewState).toBe('none');
    expect(logger.find('gitea.reviewsUnavailable').length).toBe(1);
  });

  it('get reports a cancellation that hits the review request instead of hiding it', async () => {
    const { provider, world, repo, http } = seeded();
    world.addPull(repo, { number: 1 });
    const ac = new AbortController();
    http.route(/\/reviews/, () => {
      ac.abort();
      return { error: 'Cancelled' };
    });
    expect(code(await provider.pullRequests.get(repoId(), 1, { signal: ac.signal }))).toBe(
      'Cancelled',
    );
  });

  it('get of a closed pull request makes a single request; mergeable is null then', async () => {
    const { provider, world, repo, http } = seeded();
    world.addPull(repo, { number: 1, state: 'closed' });
    const pr = val(await provider.pullRequests.get(repoId(), 1));
    expect(pr.mergeable).toBeNull();
    expect(http.requests).toHaveLength(1);
  });

  it('get of an open pull request exposes mergeable; a missing number is NotFound', async () => {
    const { provider, world, repo } = seeded();
    world.addPull(repo, { number: 1, mergeable: false });
    expect(val(await provider.pullRequests.get(repoId(), 1)).mergeable).toBe(false);
    expect(code(await provider.pullRequests.get(repoId(), 99))).toBe('NotFound');
  });

  it('a pull request whose fork was deleted has a null head repository and clone URL', async () => {
    const { provider, world, repo, http } = seeded();
    world.addPull(repo, { number: 1, head: { repo: 'gone/app' } });
    const pr = val(await provider.pullRequests.get(repoId(), 1));
    expect(pr.head.repo).toBeNull();
    expect(pr.head.cloneUrl).toBeNull();
    expect(pr.checkoutRef).toBe('refs/pull/1/head');
    expect(http.requests.length).toBeGreaterThan(0);
  });

  it('rejects non-positive and fractional numbers before any request', async () => {
    const { provider, http } = seeded();
    for (const n of [0, -1, 1.5, Number.NaN, Number.MAX_SAFE_INTEGER + 1]) {
      expect(code(await provider.pullRequests.get(repoId(), n))).toBe('InvalidArgument');
      expect(code(await provider.issues.get(repoId(), n))).toBe('InvalidArgument');
    }
    expect(http.requests).toHaveLength(0);
  });

  it('diff returns the unified diff text exactly (CRLF, unicode, no trailing newline)', async () => {
    const { provider, world, repo } = seeded();
    const diff =
      'diff --git a/é.txt b/é.txt\r\n--- a/é.txt\r\n+++ b/é.txt\r\n@@ -1 +1 @@\r\n-ü\r\n+日本語\r\n\\ No newline at end of file';
    world.addPull(repo, { number: 1, diff });
    expect(val(await provider.pullRequests.diff(repoId(), 1))).toBe(diff);
    expect(code(await provider.pullRequests.diff(repoId(), 2))).toBe('NotFound');
  });

  it('diff handles a multi-megabyte diff', async () => {
    const { provider, world, repo } = seeded();
    const line = '+' + 'x'.repeat(99) + '\n';
    const diff = `diff --git a/f b/f\n${line.repeat(50_000)}`;
    world.addPull(repo, { number: 1, diff });
    const out = val(await provider.pullRequests.diff(repoId(), 1));
    expect(out.length).toBe(diff.length);
  });
});

describe('pull requests: create', () => {
  it('creates a pull request with labels resolved to ids and assignees', async () => {
    const { provider, world, repo, http } = seeded();
    world.addBranch(repo, 'topic');
    world.addLabel(repo, 'bug');
    world.addLabel(repo, 'Docs');
    const pr = val(
      await provider.pullRequests.create(repoId(), {
        ...prSpec,
        labels: ['BUG', 'Docs', 'bug'],
        assignees: ['bob'],
      }),
    );
    expect(pr.title).toBe('Add things');
    expect([...pr.labels].sort()).toEqual(['Docs', 'bug']);
    expect(pr.assignees.map((a) => a.login)).toEqual(['bob']);
    expect(pr.author.login).toBe('ann');
    const post = http.requests.find((r) => r.method === 'POST' && r.url.endsWith('/pulls'));
    expect(bodyOf(post)).toMatchObject({
      head: 'topic',
      base: 'main',
      labels: [1, 2],
    });
  });

  it('an unknown label is InvalidArgument and nothing is created', async () => {
    const { provider, world, repo } = seeded();
    world.addBranch(repo, 'topic');
    const e = fail(await provider.pullRequests.create(repoId(), { ...prSpec, labels: ['nope'] }));
    expect(e.code).toBe('InvalidArgument');
    expect(e.details['labels']).toEqual(['nope']);
    expect(repo.pulls).toHaveLength(0);
  });

  it('creates a draft with the WIP prefix and reads it back as a draft with the clean title', async () => {
    const { provider, world, repo, http } = seeded();
    world.addBranch(repo, 'topic');
    const pr = val(await provider.pullRequests.create(repoId(), { ...prSpec, draft: true }));
    expect(pr).toMatchObject({ draft: true, title: 'Add things' });
    expect(repo.pulls[0]?.title).toBe('WIP: Add things');
    const post = http.requests.find((r) => r.method === 'POST');
    expect(bodyOf(post).title).toBe('WIP: Add things');
  });

  it('does not double the WIP prefix', async () => {
    const { provider, world, repo } = seeded();
    world.addBranch(repo, 'topic');
    val(await provider.pullRequests.create(repoId(), { ...prSpec, title: 'wip: x', draft: true }));
    expect(repo.pulls[0]?.title).toBe('wip: x');
  });

  it('a duplicate pull request is PreconditionFailed alreadyExists', async () => {
    const { provider, world, repo } = seeded();
    world.addBranch(repo, 'topic');
    val(await provider.pullRequests.create(repoId(), prSpec));
    const r = await provider.pullRequests.create(repoId(), prSpec);
    expect(code(r)).toBe('PreconditionFailed');
    expect(reason(r)).toBe('alreadyExists');
  });

  it('a missing head branch is NotFound; same head and base is InvalidArgument', async () => {
    const { provider, world, repo } = seeded();
    expect(code(await provider.pullRequests.create(repoId(), prSpec))).toBe('NotFound');
    world.addBranch(repo, 'main2');
    expect(
      code(await provider.pullRequests.create(repoId(), { ...prSpec, head: { branch: 'main' } })),
    ).toBe('InvalidArgument');
  });

  it('validates the input before any request', async () => {
    const { provider, http } = seeded();
    const bad = [
      { ...prSpec, title: '  ' },
      { ...prSpec, head: { branch: 'a b' } },
      { ...prSpec, base: '../x' },
      { ...prSpec, reviewers: ['x y'] },
      { ...prSpec, assignees: ['a&b'] },
      { ...prSpec, head: { branch: 'x', repo: { host, owner: '..', name: 'a' } } },
    ];
    for (const spec of bad)
      expect(code(await provider.pullRequests.create(repoId(), spec))).toBe('InvalidArgument');
    expect(http.requests).toHaveLength(0);
  });

  it('a head in a fork is sent as owner:branch; the same repository sends the bare branch', async () => {
    const { provider, world, repo, http } = seeded();
    const fork = world.addRepo('bob', 'app', { parent: 'acme/app' });
    world.addBranch(fork, 'topic');
    const pr = val(
      await provider.pullRequests.create(repoId(), {
        ...prSpec,
        head: { branch: 'topic', repo: repoId('bob') },
      }),
    );
    expect(pr.head.repo).toEqual(repoId('bob'));
    expect(pr.head.cloneUrl).toBe('https://git.example.test/bob/app.git');
    expect(bodyOf(http.requests.find((r) => r.method === 'POST')).head).toBe('bob:topic');
    world.addBranch(repo, 'same');
    val(
      await provider.pullRequests.create(repoId(), {
        ...prSpec,
        head: { branch: 'same', repo: repoId('ACME', 'APP') },
      }),
    );
    const last = http.requests.filter((r) => r.method === 'POST').at(-1);
    expect(bodyOf(last).head).toBe('same');
  });

  it('requests reviewers after creation and returns the refreshed pull request', async () => {
    const { provider, world, repo } = seeded();
    world.addBranch(repo, 'topic');
    const pr = val(await provider.pullRequests.create(repoId(), { ...prSpec, reviewers: ['bob'] }));
    expect(pr.reviewers.map((r) => r.login)).toEqual(['bob']);
    expect(pr.reviewState).toBe('reviewRequired');
    expect(repo.pulls[0]?.state).toBe('open');
  });

  it('closes the new pull request again when the reviewer request fails (rollback)', async () => {
    const { provider, world, repo } = seeded();
    world.addBranch(repo, 'topic');
    const r = await provider.pullRequests.create(repoId(), { ...prSpec, reviewers: ['ghost'] });
    expect(code(r)).toBe('NotFound');
    expect(repo.pulls).toHaveLength(1);
    expect(repo.pulls[0]?.state).toBe('closed');
    // The slot is free again: a corrected retry succeeds.
    const retry = val(
      await provider.pullRequests.create(repoId(), { ...prSpec, reviewers: ['bob'] }),
    );
    expect(retry.number).not.toBe(repo.pulls[0]?.number);
  });

  it('logs when the rollback itself fails and still returns the original error', async () => {
    const { provider, world, repo, logger } = seeded();
    world.addBranch(repo, 'topic');
    world.failPaths.push({ match: /PATCH .*\/pulls\/\d+$/, status: 500, times: 9 });
    const r = await provider.pullRequests.create(repoId(), { ...prSpec, reviewers: ['ghost'] });
    expect(code(r)).toBe('NotFound');
    expect(logger.find('gitea.rollbackFailed')).toHaveLength(1);
  });

  it('rolls back even when the caller cancels during the reviewer request', async () => {
    const { provider, world, repo, http } = seeded();
    world.addBranch(repo, 'topic');
    const ac = new AbortController();
    http.route(/requested_reviewers$/, () => {
      ac.abort();
      return { error: 'Cancelled' };
    });
    const r = await provider.pullRequests.create(
      repoId(),
      { ...prSpec, reviewers: ['bob'] },
      { signal: ac.signal },
    );
    expect(code(r)).toBe('Cancelled');
    expect(repo.pulls[0]?.state).toBe('closed');
  });

  it('keeps title and body bytes intact (unicode, CRLF, emoji)', async () => {
    const { provider, world, repo } = seeded();
    world.addBranch(repo, 'topic');
    const title = 'Ünïcode 日本語 🚀';
    const body = 'line1\r\nline2\r\n\r\n```\r\ncode\r\n```';
    const pr = val(await provider.pullRequests.create(repoId(), { ...prSpec, title, body }));
    expect(pr.title).toBe(title);
    expect(pr.body).toBe(body);
  });

  it('create requires credentials', async () => {
    const { connect, world, repo } = seeded();
    world.addBranch(repo, 'topic');
    expect(code(await connect(null).pullRequests.create(repoId(), prSpec))).toBe('AuthFailed');
  });
});

describe('pull requests: merge', () => {
  it('merges with every method and returns the merge commit', async () => {
    for (const method of ['merge', 'squash', 'rebase'] as const) {
      const { provider, world, repo, http } = seeded();
      const p = world.addPull(repo, { number: 1 });
      const m = val(await provider.pullRequests.merge(repoId(), 1, { method }));
      expect(m.merged).toBe(true);
      expect(m.sha).toBe(p.merge_commit_sha);
      expect(m.sha).toMatch(/^[0-9a-f]{40}$/);
      const post = http.requests.find((r) => r.url.endsWith('/merge'));
      expect(bodyOf(post)).toEqual({ Do: method });
    }
  });

  it('passes title, message and delete-branch through', async () => {
    const { provider, world, repo, http } = seeded();
    world.addPull(repo, { number: 1 });
    val(
      await provider.pullRequests.merge(repoId(), 1, {
        method: 'squash',
        title: 'T',
        message: 'M\r\nN',
        deleteBranch: true,
      }),
    );
    const post = http.requests.find((r) => r.url.endsWith('/merge'));
    expect(bodyOf(post)).toEqual({
      Do: 'squash',
      MergeTitleField: 'T',
      MergeMessageField: 'M\r\nN',
      delete_branch_after_merge: true,
    });
    expect(repo.branches.has('feature-1')).toBe(false);
  });

  it('a moved head is PreconditionFailed headChanged and nothing is merged', async () => {
    const { provider, world, repo, http } = seeded();
    const p = world.addPull(repo, { number: 1 });
    const r = await provider.pullRequests.merge(repoId(), 1, {
      method: 'merge',
      expectedHeadSha: 'f'.repeat(40),
    });
    expect(code(r)).toBe('PreconditionFailed');
    expect(reason(r)).toBe('headChanged');
    expect(p.merged).toBe(false);
    expect(http.requests.some((x) => x.url.endsWith('/merge'))).toBe(false);
  });

  it('accepts an abbreviated expected head and sends the full head_commit_id to the server', async () => {
    const { provider, world, repo, http } = seeded();
    const p = world.addPull(repo, { number: 1 });
    val(
      await provider.pullRequests.merge(repoId(), 1, {
        method: 'merge',
        expectedHeadSha: p.head.sha.slice(0, 12).toUpperCase(),
      }),
    );
    const post = http.requests.find((r) => r.url.endsWith('/merge'));
    expect(bodyOf(post).head_commit_id).toBe(p.head.sha);
  });

  it('a server-side head mismatch (409) is headChanged; other 409 is conflict', async () => {
    const { provider, world, repo } = seeded();
    world.addPull(repo, { number: 1 });
    world.failPaths.push({
      match: /POST .*\/merge$/,
      status: 409,
      message: 'Head branch is out of date',
      times: 1,
    });
    expect(reason(await provider.pullRequests.merge(repoId(), 1, { method: 'merge' }))).toBe(
      'headChanged',
    );
    world.failPaths.push({
      match: /POST .*\/merge$/,
      status: 409,
      message: 'Merge Conflict',
      times: 1,
    });
    expect(reason(await provider.pullRequests.merge(repoId(), 1, { method: 'merge' }))).toBe(
      'conflict',
    );
  });

  it('an invalid expected sha is InvalidArgument', async () => {
    const { provider, world, repo } = seeded();
    world.addPull(repo, { number: 1 });
    expect(
      code(
        await provider.pullRequests.merge(repoId(), 1, { method: 'merge', expectedHeadSha: 'xyz' }),
      ),
    ).toBe('InvalidArgument');
  });

  it('refuses a draft (WIP) and a conflicting pull request with a reason', async () => {
    const { provider, world, repo } = seeded();
    world.addPull(repo, { number: 1, title: 'WIP: x' });
    world.addPull(repo, { number: 2, mergeable: false });
    expect(reason(await provider.pullRequests.merge(repoId(), 1, { method: 'merge' }))).toBe(
      'draft',
    );
    expect(reason(await provider.pullRequests.merge(repoId(), 2, { method: 'merge' }))).toBe(
      'notMergeable',
    );
  });

  it('a closed or already merged pull request is refused before the merge request', async () => {
    const { provider, world, repo } = seeded();
    world.addPull(repo, { number: 1, state: 'closed' });
    world.addPull(repo, {
      number: 2,
      state: 'closed',
      merged: true,
      merged_at: '2024-01-01T00:00:00Z',
    });
    const spec = {
      method: 'merge' as const,
      expectedHeadSha: world.repos.get('acme/app')?.pulls[0]?.head.sha ?? '',
    };
    expect(reason(await provider.pullRequests.merge(repoId(), 1, spec))).toBe('closed');
    const spec2 = { method: 'merge' as const, expectedHeadSha: repo.pulls[1]?.head.sha ?? '' };
    expect(reason(await provider.pullRequests.merge(repoId(), 2, spec2))).toBe('alreadyMerged');
  });

  it('merging a missing pull request is NotFound; anonymous is AuthFailed', async () => {
    const { provider, connect, world, repo } = seeded();
    world.addPull(repo, { number: 1 });
    expect(code(await provider.pullRequests.merge(repoId(), 9, { method: 'merge' }))).toBe(
      'NotFound',
    );
    expect(code(await connect(null).pullRequests.merge(repoId(), 1, { method: 'merge' }))).toBe(
      'AuthFailed',
    );
  });

  it('still reports the merge when the read-back of the merge commit fails', async () => {
    const { provider, world, repo } = seeded();
    world.addPull(repo, { number: 1 });
    world.failPaths.push({ match: /GET .*\/pulls\/1$/, status: 404, times: 1 });
    const m = val(await provider.pullRequests.merge(repoId(), 1, { method: 'merge' }));
    expect(m).toEqual({ merged: true, sha: null });
  });
});

describe('pull requests: review', () => {
  it('maps events and line comments (left = old_position, right = new_position)', async () => {
    const { connect, world, repo, http } = seeded();
    world.addPull(repo, { number: 1, user: 'bob' });
    const provider = connect(goodToken);
    const r = val(
      await provider.pullRequests.review(repoId(), 1, {
        event: 'requestChanges',
        body: 'Please fix',
        comments: [
          { path: 'a.txt', line: 3, side: 'right', body: 'nit' },
          { path: 'b.txt', line: 7, side: 'left', body: 'why', suggestion: 'x = 1' },
        ],
      }),
    );
    expect(r.state).toBe('requestChanges');
    expect(r.webUrl).toContain('/pulls/1#review-');
    const body = bodyOf(http.requests.at(-1));
    expect(body.event).toBe('REQUEST_CHANGES');
    expect(body.comments?.[0]).toEqual({ path: 'a.txt', body: 'nit', new_position: 3 });
    expect(body.comments?.[1]).toEqual({
      path: 'b.txt',
      body: 'why\n\n```suggestion\nx = 1\n```',
      old_position: 7,
    });
  });

  it('approves; approving your own pull request is InvalidArgument', async () => {
    const { provider, world, repo } = seeded();
    world.addPull(repo, { number: 1, user: 'bob' });
    world.addPull(repo, { number: 2, user: 'ann' });
    expect(
      val(
        await provider.pullRequests.review(repoId(), 1, {
          event: 'approve',
          body: '',
          comments: [],
        }),
      ).state,
    ).toBe('approve');
    expect(
      code(
        await provider.pullRequests.review(repoId(), 2, {
          event: 'approve',
          body: '',
          comments: [],
        }),
      ),
    ).toBe('InvalidArgument');
  });

  it('an empty comment review is refused locally; bad comment positions too', async () => {
    const { provider, world, repo, http } = seeded();
    world.addPull(repo, { number: 1 });
    expect(
      code(
        await provider.pullRequests.review(repoId(), 1, {
          event: 'comment',
          body: ' ',
          comments: [],
        }),
      ),
    ).toBe('InvalidArgument');
    for (const c of [
      { path: '', line: 1, side: 'right' as const, body: 'x' },
      { path: 'a', line: 0, side: 'right' as const, body: 'x' },
      { path: 'a', line: 1.5, side: 'left' as const, body: 'x' },
    ])
      expect(
        code(
          await provider.pullRequests.review(repoId(), 1, {
            event: 'comment',
            body: 'b',
            comments: [c],
          }),
        ),
      ).toBe('InvalidArgument');
    expect(http.requests).toHaveLength(0);
  });

  it('review of a missing pull request is NotFound', async () => {
    const { provider } = seeded();
    expect(
      code(
        await provider.pullRequests.review(repoId(), 5, {
          event: 'comment',
          body: 'x',
          comments: [],
        }),
      ),
    ).toBe('NotFound');
  });
});

describe('issues', () => {
  it('lists open issues only (no pull requests), with filters', async () => {
    const { provider, world, repo } = seeded();
    const bug = world.addLabel(repo, 'bug');
    world.addIssue(repo, {
      number: 1,
      title: 'Crash on start',
      labels: [bug],
      user: 'bob',
      assignees: ['ann'],
    });
    world.addIssue(repo, { number: 2, title: 'Typo', state: 'closed' });
    world.addPull(repo, { number: 3 });
    const nums = async (q: object): Promise<number[]> =>
      val(await provider.issues.list(repoId(), q)).items.map((i) => i.number);
    expect(await nums({})).toEqual([1]);
    expect(await nums({ state: 'all' })).toEqual([2, 1]);
    expect(await nums({ state: 'closed' })).toEqual([2]);
    expect(await nums({ labels: ['bug'] })).toEqual([1]);
    expect(await nums({ labels: ['other'] })).toEqual([]);
    expect(await nums({ author: 'bob' })).toEqual([1]);
    expect(await nums({ assignee: 'ann' })).toEqual([1]);
    expect(await nums({ search: 'crash' })).toEqual([1]);
  });

  it('filters pull requests out even when an old server ignores type=issues', async () => {
    const { provider, world, repo, http } = seeded();
    world.addIssue(repo, { number: 1 });
    world.addPull(repo, { number: 2 });
    http.route(/\/issues\?/, (req) => {
      const u = new URL(req.url);
      u.searchParams.delete('type');
      const r = world.handle({ ...req, url: u.toString() });
      return { status: r.status, headers: r.headers ?? {}, body: r.body ?? '' };
    });
    expect(val(await provider.issues.list(repoId(), {})).items.map((i) => i.number)).toEqual([1]);
  });

  it('rejects label filters containing commas and unsafe logins', async () => {
    const { provider } = seeded();
    expect(code(await provider.issues.list(repoId(), { labels: ['a,b'] }))).toBe('InvalidArgument');
    expect(code(await provider.issues.list(repoId(), { author: 'x y' }))).toBe('InvalidArgument');
    expect(code(await provider.issues.list(repoId(), { assignee: '?' }))).toBe('InvalidArgument');
  });

  it('get maps key, labels and assignees; a pull request number is NotFound', async () => {
    const { provider, world, repo } = seeded();
    const l = world.addLabel(repo, 'bug');
    world.addIssue(repo, { number: 5, labels: [l], assignees: ['bob'], body: 'a\r\nb' });
    world.addPull(repo, { number: 6 });
    const i = val(await provider.issues.get(repoId(), 5));
    expect(i).toMatchObject({
      number: 5,
      key: '#5',
      labels: ['bug'],
      body: 'a\r\nb',
      state: 'open',
    });
    expect(i.assignees.map((a) => a.login)).toEqual(['bob']);
    expect(i.webUrl).toBe('https://git.example.test/acme/app/issues/5');
    const e = fail(await provider.issues.get(repoId(), 6));
    expect(e.code).toBe('NotFound');
    expect(code(await provider.issues.get(repoId(), 77))).toBe('NotFound');
  });

  it('creates an issue with labels and assignees; blank title and unknown assignee are InvalidArgument', async () => {
    const { provider, world, repo } = seeded();
    world.addLabel(repo, 'bug');
    const i = val(
      await provider.issues.create(repoId(), {
        title: 'New 🐞',
        body: 'x',
        labels: ['bug'],
        assignees: ['bob'],
      }),
    );
    expect(i).toMatchObject({ title: 'New 🐞', labels: ['bug'] });
    expect(i.author.login).toBe('ann');
    expect(
      code(
        await provider.issues.create(repoId(), { title: ' ', body: '', labels: [], assignees: [] }),
      ),
    ).toBe('InvalidArgument');
    expect(
      code(
        await provider.issues.create(repoId(), {
          title: 't',
          body: '',
          labels: [],
          assignees: ['ghost'],
        }),
      ),
    ).toBe('InvalidArgument');
    expect(
      code(
        await provider.issues.create(repoId(), {
          title: 't',
          body: '',
          labels: ['zzz'],
          assignees: [],
        }),
      ),
    ).toBe('InvalidArgument');
  });

  it('updates fields, state and labels; an empty patch only reads', async () => {
    const { provider, world, repo, http } = seeded();
    world.addLabel(repo, 'bug');
    world.addLabel(repo, 'ui');
    world.addIssue(repo, { number: 1, title: 'Old', labels: [1] });
    const u = val(
      await provider.issues.update(repoId(), 1, {
        title: 'New',
        body: 'b',
        state: 'closed',
        labels: ['ui'],
        assignees: ['bob'],
      }),
    );
    expect(u).toMatchObject({ title: 'New', body: 'b', state: 'closed', labels: ['ui'] });
    expect(u.assignees.map((a) => a.login)).toEqual(['bob']);
    const mark = http.requests.length;
    val(await provider.issues.update(repoId(), 1, {}));
    expect(http.requests.slice(mark).map((r) => r.method)).toEqual(['GET']);
  });

  it('a label-only update does not patch the issue; a fields-only update does not read labels', async () => {
    const { provider, world, repo, http } = seeded();
    world.addLabel(repo, 'bug');
    world.addIssue(repo, { number: 1 });
    val(await provider.issues.update(repoId(), 1, { labels: ['bug'] }));
    expect(http.requests.some((r) => r.method === 'PATCH')).toBe(false);
    expect(repo.issues[0]?.labels).toEqual([1]);
    const mark = http.requests.length;
    val(await provider.issues.update(repoId(), 1, { title: 'x' }));
    expect(http.requests.slice(mark).map((r) => `${r.method} ${new URL(r.url).pathname}`)).toEqual([
      'PATCH /api/v1/repos/acme/app/issues/1',
    ]);
  });

  it('an unknown label in an update changes nothing', async () => {
    const { provider, world, repo } = seeded();
    world.addIssue(repo, { number: 1, title: 'Keep' });
    const r = await provider.issues.update(repoId(), 1, { title: 'Lost', labels: ['nope'] });
    expect(code(r)).toBe('InvalidArgument');
    expect(repo.issues[0]?.title).toBe('Keep');
  });

  it('restores title, body, state and assignees when the label write fails (rollback)', async () => {
    const { provider, world, repo, logger } = seeded();
    world.addLabel(repo, 'bug');
    world.addIssue(repo, { number: 1, title: 'Old', body: 'old', assignees: ['bob'] });
    world.failPaths.push({ match: /PUT .*\/labels$/, status: 500, times: 9 });
    const r = await provider.issues.update(repoId(), 1, {
      title: 'New',
      body: 'new',
      state: 'closed',
      assignees: ['ann'],
      labels: ['bug'],
    });
    expect(code(r)).toBe('Io');
    expect(repo.issues[0]).toMatchObject({
      title: 'Old',
      body: 'old',
      state: 'open',
      assignees: ['bob'],
    });
    expect(logger.find('gitea.rollbackFailed')).toHaveLength(0);
  });

  it('updating a pull request number as an issue is NotFound', async () => {
    const { provider, world, repo } = seeded();
    world.addPull(repo, { number: 3 });
    expect(code(await provider.issues.update(repoId(), 3, { title: 'x' }))).toBe('NotFound');
  });

  it('updating a missing issue is NotFound and blank titles are refused locally', async () => {
    const { provider, world, repo } = seeded();
    world.addIssue(repo, { number: 1 });
    expect(code(await provider.issues.update(repoId(), 9, { title: 'x' }))).toBe('NotFound');
    expect(code(await provider.issues.update(repoId(), 1, { title: '' }))).toBe('InvalidArgument');
    expect(code(await provider.issues.update(repoId(), 1, { assignees: ['a b'] }))).toBe(
      'InvalidArgument',
    );
  });

  it('organisation labels are used when the repository does not have the label', async () => {
    const { provider, world, repo, http } = seeded();
    world.addIssue(repo, { number: 1 });
    http.route(/\/orgs\/acme\/labels/, {
      status: 200,
      body: JSON.stringify([{ id: 42, name: 'org-wide' }]),
    });
    repo.labels.push({ id: 42, name: 'org-wide' });
    // The repository endpoint lacks it; the organisation endpoint has it.
    http.route(/\/repos\/acme\/app\/labels/, { status: 200, body: '[]' });
    http.route({ method: 'PUT', url: /labels$/ }, { status: 200, body: '[]' });
    val(await provider.issues.update(repoId(), 1, { labels: ['org-wide'] }));
    const put = http.requests.find((r) => r.method === 'PUT');
    expect(bodyOf(put)).toEqual({ labels: [42] });
  });
});

describe('ciStatus', () => {
  it('maps the combined state and every check', async () => {
    const { provider, world, repo } = seeded();
    const pr = world.addPull(repo, { number: 1 });
    repo.statuses.set(pr.head.sha, [
      {
        context: 'build',
        status: 'success',
        target_url: 'https://ci.example/1',
        description: 'ok',
      },
      { context: 'lint', status: 'warning' },
      { context: '', status: 'failure' },
    ]);
    const ci = val(await provider.ciStatus(repoId(), pr.head.sha));
    expect(ci.state).toBe('failure');
    expect(ci.sha).toBe(pr.head.sha);
    expect(ci.url).toBe(`https://git.example.test/acme/app/commit/${pr.head.sha}`);
    expect(ci.checks).toEqual([
      { name: 'build', state: 'success', url: 'https://ci.example/1', description: 'ok' },
      { name: 'lint', state: 'pending', url: null },
      { name: 'default', state: 'failure', url: null },
    ]);
  });

  it('no statuses is none; a branch name works, including slashes', async () => {
    const { provider, world, repo, http } = seeded();
    world.addBranch(repo, 'feature/x y');
    expect(val(await provider.ciStatus(repoId(), 'main')).state).toBe('none');
    expect(code(await provider.ciStatus(repoId(), 'feature/x y'))).toBe('InvalidArgument');
    world.addBranch(repo, 'release/1.0');
    expect(val(await provider.ciStatus(repoId(), 'release/1.0')).checks).toEqual([]);
    expect(http.requests.at(-1)?.url).toContain('/commits/release/1.0/status');
  });

  it('an unknown ref is NotFound; invalid refs never reach the server', async () => {
    const { provider, http } = seeded();
    expect(code(await provider.ciStatus(repoId(), 'nope'))).toBe('NotFound');
    const mark = http.requests.length;
    for (const ref of ['', 'a..b', 'x\ny', 'a?b', '/abs', 'trail/', 'a b'])
      expect(code(await provider.ciStatus(repoId(), ref))).toBe('InvalidArgument');
    expect(http.requests).toHaveLength(mark);
  });
});

describe('templates', () => {
  it('finds the default template and a template directory', async () => {
    const { provider, repo } = seeded();
    repo.files.set('README.md', 'x');
    repo.files.set('.gitea/PULL_REQUEST_TEMPLATE.md', 'Default body\r\n- [ ] tests');
    repo.files.set('.github/PULL_REQUEST_TEMPLATE.md', 'ignored: second default');
    repo.files.set('.github/PULL_REQUEST_TEMPLATE/bugfix.md', '## Bug');
    repo.files.set('.github/PULL_REQUEST_TEMPLATE/feature.md', '## Feature');
    repo.files.set('.github/PULL_REQUEST_TEMPLATE/config.yml', 'x');
    const t = val(await provider.templates(repoId()));
    expect(t).toEqual([
      { name: 'default', body: 'Default body\r\n- [ ] tests' },
      { name: 'bugfix.md', body: '## Bug' },
      { name: 'feature.md', body: '## Feature' },
    ]);
  });

  it('a repository without templates (or without files) has none', async () => {
    const { provider, repo } = seeded();
    expect(val(await provider.templates(repoId()))).toEqual([]);
    repo.files.set('src/a.ts', 'x');
    expect(val(await provider.templates(repoId()))).toEqual([]);
  });

  it('recognises lower-case and .txt template names; caps the number of templates', async () => {
    const { provider, repo } = seeded();
    repo.files.set('pull_request_template.txt', 'txt body');
    for (let i = 0; i < 30; i++)
      repo.files.set(`docs/PULL_REQUEST_TEMPLATE/t${String(i).padStart(2, '0')}.md`, `b${i}`);
    const t = val(await provider.templates(repoId()));
    expect(t[0]).toEqual({ name: 'default', body: 'txt body' });
    expect(t).toHaveLength(20);
  });

  it('propagates server failures other than NotFound and honours cancellation', async () => {
    const { provider, world } = seeded();
    world.failPaths.push({ match: /contents/, status: 403, times: 1 });
    expect(code(await provider.templates(repoId()))).toBe('AuthFailed');
    const ac = new AbortController();
    ac.abort();
    expect(code(await provider.templates(repoId(), { signal: ac.signal }))).toBe('Cancelled');
  });
});

describe('uploadSshKey', () => {
  const key =
    'ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIFakeFakeFakeFakeFakeFakeFakeFakeFakeFakeFake me@laptop';

  it('uploads and returns the id and title', async () => {
    const { provider, http } = seeded();
    const k = val(await provider.uploadSshKey('Laptop', key));
    expect(k).toEqual({ id: '1', title: 'Laptop' });
    expect(bodyOf(http.requests[0])).toEqual({
      title: 'Laptop',
      key,
      read_only: false,
    });
  });

  it('a key already on the account is PreconditionFailed alreadyExists', async () => {
    const { provider } = seeded();
    val(await provider.uploadSshKey('A', key));
    expect(reason(await provider.uploadSshKey('B', key))).toBe('alreadyExists');
  });

  it('validates title and key format locally', async () => {
    const { provider, http } = seeded();
    for (const [t, k] of [
      ['', key],
      ['x'.repeat(256), key],
      ['a\nb', key],
      ['T', 'not a key'],
      ['T', `${key}\nssh-rsa AAAA`],
      ['T', 'ssh-rsa'],
      ['T', 'ssh-ed25519 !!!'],
      ['T', `ssh-ed25519 ${'A'.repeat(20_000)}`],
    ] as const)
      expect(code(await provider.uploadSshKey(t, k))).toBe('InvalidArgument');
    expect(http.requests).toHaveLength(0);
  });

  it('accepts a key without comment and trims whitespace; anonymous is AuthFailed', async () => {
    const { provider, connect } = seeded();
    expect(
      code(await provider.uploadSshKey('T', `  ssh-rsa AAAAB3NzaC1yc2EAAAADAQABAAABAQ==  \n`)),
    ).toBe('ok');
    expect(code(await connect(null).uploadSshKey('T', key))).toBe('AuthFailed');
  });
});

describe('errors, retries and cancellation through the provider', () => {
  it('a rate limit is retryable Io with reason and retryAfterMs', async () => {
    const { provider, world, repo } = seeded();
    world.addPull(repo, { number: 1 });
    world.rateLimitNext = 3600;
    const e = fail(await provider.pullRequests.list(repoId(), {}));
    expect(e.code).toBe('Io');
    expect(e.retryable).toBe(true);
    expect(e.details['reason']).toBe('rateLimited');
    expect(e.details['retryAfterMs']).toBe(3_600_000);
  });

  it('a cancelled signal is Cancelled without a request', async () => {
    const { provider, http } = seeded();
    const ac = new AbortController();
    ac.abort();
    expect(code(await provider.pullRequests.list(repoId(), {}, { signal: ac.signal }))).toBe(
      'Cancelled',
    );
    expect(code(await provider.repo(repoId(), { signal: ac.signal }))).toBe('Cancelled');
    expect(http.requests).toHaveLength(0);
  });

  it('server errors are retryable Io after the retries', async () => {
    const { provider, world, clock } = seeded();
    world.failPaths.push({ match: /GET .*\/repos\/acme\/app$/, status: 500, times: 99 });
    const pending = provider.repo(repoId());
    await clock.advance(0);
    await clock.runAll();
    const e = fail(await pending);
    expect(e.code).toBe('Io');
    expect(e.retryable).toBe(true);
  });

  it('the token never appears in errors or log records', async () => {
    const { provider, world, logger } = seeded();
    world.failPaths.push({ match: /./, status: 401, message: `bad token ${goodToken}`, times: 1 });
    const e = fail(await provider.repo(repoId()));
    expect(JSON.stringify(e.message)).not.toContain(goodToken);
    expect(JSON.stringify(e.details)).not.toContain(goodToken);
    expect(JSON.stringify(logger.records)).not.toContain(goodToken);
  });

  it('a malformed JSON body is ParseError', async () => {
    const { provider, http } = seeded();
    http.route(/\/repos\/acme\/app$/, { status: 200, body: '<html>proxy login</html>' });
    expect(code(await provider.repo(repoId()))).toBe('ParseError');
  });

  it('a payload of the wrong shape is ParseError, not an exception', async () => {
    const { provider, http } = seeded();
    http.route(/\/pulls\?/, { status: 200, body: '{"not":"a list"}' });
    expect(code(await provider.pullRequests.list(repoId(), {}))).toBe('ParseError');
    http.route(/\/pulls\?/, { status: 200, body: '[1,2]' });
    expect(code(await provider.pullRequests.list(repoId(), {}))).toBe('ParseError');
    http.route(/\/user$/, { status: 200, body: '{}' });
    expect(code(await provider.currentUser())).toBe('ParseError');
  });
});

describe('sub-path installations', () => {
  it('serves /gitea/api/v1 and keeps every request under the base URL', async () => {
    const rig = makeRig({ baseUrl: 'https://git.example.test/gitea' });
    rig.world.addRepo('acme', 'app');
    const r = val(await rig.provider.repo(repoId()));
    expect(r.webUrl).toBe('https://git.example.test/gitea/acme/app');
    expect(rig.http.requests[0]?.url).toBe('https://git.example.test/gitea/api/v1/repos/acme/app');
  });
});
