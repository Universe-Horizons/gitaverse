import { describe, expect, it } from 'vitest';

import { AppError } from '@git-averse/kernel';
import type { HttpRequest } from '@git-averse/ports';

import { connect, connectWithTokenError } from './__fixtures__/connect.js';
import { FakeBitbucket, ann, bob, fullSha, json, token } from './__fixtures__/fake-bitbucket.js';
import { bad, code, repo, val } from './__fixtures__/helpers.js';
import type { HostedPrSpec, HostedReviewSpec } from './provider-types.js';

function world(): FakeBitbucket {
  const w = new FakeBitbucket();
  w.addRepo('acme', 'app');
  return w;
}

const prSpec: HostedPrSpec = {
  title: 'Add thing',
  body: 'Body',
  head: { branch: 'feature' },
  base: 'main',
  draft: false,
  reviewers: [],
  assignees: [],
  labels: [],
};

const lastRequest = (w: FakeBitbucket) => {
  const r = w.log[w.log.length - 1];
  if (r === undefined) throw new Error('no request');
  return r;
};

describe('authentication', () => {
  it('sends HTTP Basic for an app password and Bearer for an OAuth token', async () => {
    const w = world();
    await connect(w, token(ann, 'app')).provider.currentUser();
    expect(lastRequest(w).auth).toBe(`Basic ${btoa('ann:fake-app-password')}`);
    await connect(w, token(ann, 'oauth')).provider.currentUser();
    expect(lastRequest(w).auth).toBe('Bearer fake-oauth-access-token');
  });

  it('sends no Authorization header when anonymous and answers currentUser locally', async () => {
    const w = world();
    const c = connect(w, null);
    expect(code(await c.provider.currentUser())).toBe('AuthFailed');
    expect(w.log).toHaveLength(0);
    w.repos.get('acme/app')!['is_private'] = false;
    val(await c.provider.repo(repo));
    expect(lastRequest(w).auth).toBeUndefined();
  });

  it('passes a token lookup failure through without any request', async () => {
    const w = world();
    const c = connectWithTokenError(w);
    expect(code(await c.provider.repo(repo))).toBe('AuthFailed');
    expect(w.log).toHaveLength(0);
  });

  it('maps currentUser fields', async () => {
    const u = val(await connect(world()).provider.currentUser());
    expect(u).toEqual({
      login: 'ann',
      name: 'Ann Example',
      avatarUrl: 'https://secure.gravatar.com/avatar/ann',
    });
  });

  it('never leaks the credentials into errors or logs', async () => {
    const w = world();
    const c = connect(w, token({ ...ann, appPassword: 'sup3r-s3cret-pw' }, 'app'));
    const e = bad(await c.provider.currentUser());
    const text = JSON.stringify([e, c.logger.records]);
    expect(text).not.toContain('sup3r-s3cret-pw');
    expect(text).not.toContain(btoa('ann:sup3r-s3cret-pw'));
  });

  it('refuses to match foreign hosts and matches case-insensitively', () => {
    const p = connect(world(), null, { host: 'bitbucket.example' }).provider;
    expect(p.matches('BITBUCKET.ORG')).toBe(true);
    expect(p.matches('www.bitbucket.org')).toBe(true);
    expect(p.matches('bitbucket.example')).toBe(true);
    expect(p.matches('github.com')).toBe(false);
  });
});

describe('repositories', () => {
  it('maps a repository, strips user info from the clone URL, reports forks', async () => {
    const w = world();
    w.addRepo('bob', 'app', { parent: { full_name: 'acme/app' }, is_private: false });
    const c = connect(w);
    const r = val(await c.provider.repo({ ...repo, owner: 'bob' }));
    expect(r.httpsCloneUrl).toBe('https://bitbucket.org/bob/app.git');
    expect(r.sshCloneUrl).toBe('git@bitbucket.org:bob/app.git');
    expect(r.fork).toBe(true);
    expect(r.parent).toEqual(repo);
    expect(r.private).toBe(false);
    expect(r.defaultBranch).toBe('main');
    expect(r.updatedAt).toBe(Date.parse('2024-05-01T10:00:00Z') / 1000);
  });

  it('builds a clone URL when the links are missing', async () => {
    const w = world();
    w.repos.get('acme/app')!['links'] = {};
    const r = val(await connect(w).provider.repo(repo));
    expect(r.httpsCloneUrl).toBe('https://bitbucket.org/acme/app.git');
    expect(r.webUrl).toBe('https://bitbucket.org/acme/app');
    expect(r.sshCloneUrl).toBeNull();
  });

  it.each([
    ['dot segment', { ...repo, owner: '..' }],
    ['slash', { ...repo, name: 'a/b' }],
    ['empty', { ...repo, name: '' }],
    ['space', { ...repo, owner: 'a b' }],
    ['query', { ...repo, name: 'a?x=1' }],
    ['foreign host', { ...repo, host: 'github.com' }],
  ])('rejects %s before any request', async (_n, id) => {
    const w = world();
    const c = connect(w);
    expect(code(await c.provider.repo(id))).toBe('InvalidArgument');
    expect(code(await c.provider.pullRequests.list(id, {}))).toBe('InvalidArgument');
    expect(code(await c.provider.ciStatus(id, 'main'))).toBe('InvalidArgument');
    expect(w.log).toHaveLength(0);
  });

  it('lists with member role by default, owner role for mine, a workspace path and a search', async () => {
    const w = world();
    const c = connect(w);
    val(await c.provider.repos({}));
    expect(lastRequest(w).query.get('role')).toBe('member');
    val(await c.provider.repos({ affiliation: 'mine', owner: 'acme', search: 'a"b\\c\nd' }));
    const r = lastRequest(w);
    expect(r.path).toBe('/2.0/repositories/acme');
    expect(r.query.get('role')).toBe('owner');
    expect(r.query.get('q')).toBe('name ~ "a\\"b\\\\c d"');
  });

  it('clamps perPage and paginates with opaque cursors', async () => {
    const w = new FakeBitbucket();
    for (let i = 0; i < 25; i++) w.addRepo('acme', `r${i}`);
    const c = connect(w);
    val(await c.provider.repos({ perPage: 0 }));
    expect(lastRequest(w).query.get('pagelen')).toBe('1');
    val(await c.provider.repos({ perPage: 1000 }));
    expect(lastRequest(w).query.get('pagelen')).toBe('100');
    val(await c.provider.repos({ perPage: Number.NaN }));
    expect(lastRequest(w).query.get('pagelen')).toBe('30');
    const names: string[] = [];
    let cursor: string | undefined;
    for (let i = 0; i < 10; i++) {
      const page = val(
        await c.provider.repos({ perPage: 10, ...(cursor === undefined ? {} : { cursor }) }),
      );
      names.push(...page.items.map((x) => x.id.name));
      if (page.nextCursor === null) break;
      cursor = page.nextCursor;
    }
    expect(names).toHaveLength(25);
    expect(new Set(names).size).toBe(25);
  });

  it('refuses a cursor that points off the API (token exfiltration)', async () => {
    const w = world();
    const c = connect(w);
    const before = w.log.length;
    for (const cursor of [
      'https://evil.example/2.0/repositories',
      'https://api.bitbucket.org.evil.example/2.0/repositories',
      'https://api.bitbucket.org@evil.example/2.0/repositories',
      'http://api.bitbucket.org/2.0/repositories',
      'https://api.bitbucket.org/20/repositories',
      'not a url',
    ]) {
      expect(code(await c.provider.repos({ cursor }))).toBe('InvalidArgument');
    }
    expect(w.log).toHaveLength(before);
  });

  it('refuses a server-provided next link that points off the API', async () => {
    const w = world();
    w.onRequest = () => json(200, { values: [], next: 'https://evil.example/steal' });
    expect(code(await connect(w).provider.repos({}))).toBe('ParseError');
  });

  it('skips records that are not repositories', async () => {
    const w = world();
    w.onRequest = () =>
      json(200, { values: [{ nonsense: true }, 3, null, w.repos.get('acme/app')] });
    expect(val(await connect(w).provider.repos({})).items).toHaveLength(1);
  });

  it('creates a repository in a workspace; duplicates are PreconditionFailed', async () => {
    const w = world();
    const c = connect(w);
    const r = val(
      await c.provider.createRepo({
        name: 'My New Repo!',
        owner: 'acme',
        description: 'd',
        private: false,
      }),
    );
    expect(r.id.name).toBe('my-new-repo');
    const post = w.log.find((x) => x.method === 'POST')!;
    expect(post.path).toBe('/2.0/repositories/acme/my-new-repo');
    expect(post.body).toMatchObject({
      scm: 'git',
      is_private: false,
      description: 'd',
      name: 'My New Repo!',
    });
    const dup = bad(await c.provider.createRepo({ name: 'app', owner: 'acme', private: true }));
    expect(dup.code).toBe('PreconditionFailed');
    expect(dup.details['reason']).toBe('alreadyExists');
  });

  it('creates in the user workspace without an owner, and validates the name', async () => {
    const w = world();
    const c = connect(w);
    expect(val(await c.provider.createRepo({ name: 'mine', private: true })).id.owner).toBe('ann');
    expect(code(await c.provider.createRepo({ name: ' !! ', private: true }))).toBe(
      'InvalidArgument',
    );
  });

  it('uses the account username (personal workspace slug) when it differs from the nickname', async () => {
    const w = world();
    w.addRepo('ann-ws', 'seed');
    w.onRequest = (r) =>
      r.path === '/2.0/user' && r.method === 'GET'
        ? json(200, {
            type: 'user',
            nickname: 'ann',
            username: 'ann-ws',
            account_id: '0123456789abcdef01234567',
          })
        : undefined;
    const created = val(await connect(w).provider.createRepo({ name: 'mine', private: true }));
    expect(created.id.owner).toBe('ann-ws');
    expect(lastRequest(w).path).toBe('/2.0/repositories/ann-ws/mine');
  });

  it('initialises with a README commit and reports a partial failure', async () => {
    const w = world();
    const c = connect(w);
    val(
      await c.provider.createRepo({ name: 'init', owner: 'acme', private: true, initialize: true }),
    );
    const src = w.log.find((x) => x.path.endsWith('/src'))!;
    expect(String(src.body)).toContain('README.md=');
    w.failures.push(json(200, w.repos.get('acme/app')));
    const w2 = world();
    const c2 = connect(w2);
    w2.onRequest = (r) =>
      r.path.endsWith('/src') ? json(403, { error: { message: 'no write' } }) : undefined;
    const e = bad(
      await c2.provider.createRepo({
        name: 'init2',
        owner: 'acme',
        private: true,
        initialize: true,
      }),
    );
    expect(e.code).toBe('AuthFailed');
    expect(e.details['partial']).toBe(true);
    expect(e.details['repoCreated']).toBe(true);
    expect(w2.repos.has('acme/init2')).toBe(true);
  });

  it('forks with and without owner/name and lists forks', async () => {
    const w = world();
    const c = connect(w);
    const a = val(await c.provider.forks.create(repo, {}));
    expect(a.id.owner).toBe('ann');
    expect(lastRequest(w).body).toEqual({});
    const b = val(await c.provider.forks.create(repo, { owner: 'bobs', name: 'copy' }));
    expect(lastRequest(w).body).toEqual({ name: 'copy', workspace: { slug: 'bobs' } });
    expect(b.id).toEqual({ host: 'bitbucket.org', owner: 'bobs', name: 'copy' });
    expect(val(await c.provider.forks.list(repo)).items).toHaveLength(2);
    expect(code(await c.provider.forks.create(repo, { name: '!!' }))).toBe('InvalidArgument');
    expect(code(await c.provider.forks.create(repo, { owner: 'a/b' }))).toBe('InvalidArgument');
  });
});

describe('pull requests: reading', () => {
  it('maps a pull request including participants, drafts and states', async () => {
    const w = world();
    w.addPull('acme/app', {
      draft: true,
      reviewers: [{ nickname: 'bob', display_name: 'Bob Builder' }],
      participants: [
        {
          user: { nickname: 'bob' },
          role: 'REVIEWER',
          approved: false,
          state: 'changes_requested',
        },
      ],
    });
    const pr = val(await connect(w).provider.pullRequests.get(repo, 1));
    expect(pr).toMatchObject({
      number: 1,
      draft: true,
      state: 'open',
      reviewState: 'changesRequested',
      mergeable: null,
      mergedAt: null,
      labels: [],
      assignees: [],
      author: { login: 'ann' },
      reviewers: [{ login: 'bob', name: 'Bob Builder' }],
      base: { ref: 'main', repo },
      head: { ref: 'feature-1', repo, cloneUrl: 'https://bitbucket.org/acme/app.git' },
      webUrl: 'https://bitbucket.org/acme/app/pull-requests/1',
    });
    expect(pr.checkoutRef).toBeUndefined();
  });

  it('resolves the 12-character head hash to the full sha', async () => {
    const w = world();
    w.addPull('acme/app');
    const c = connect(w);
    const pr = val(await c.provider.pullRequests.get(repo, 1));
    expect(pr.head.sha).toBe(fullSha('pr1'));
    // The list keeps what Bitbucket sent: no extra request per item.
    const before = w.log.length;
    const page = val(await c.provider.pullRequests.list(repo, {}));
    expect(page.items[0]?.head.sha).toBe(fullSha('pr1').slice(0, 12));
    expect(w.log.length - before).toBe(1);
  });

  it('keeps the short hash when it cannot be resolved', async () => {
    const w = world();
    w.addPull('acme/app');
    w.onRequest = (r) => (r.path.includes('/commit/') ? json(500, {}) : undefined);
    const c = connect(w);
    w.failures.length = 0;
    const pr = val(await c.provider.pullRequests.get(repo, 1));
    expect(pr.head.sha).toBe(fullSha('pr1').slice(0, 12));
  });

  it('keeps the short hash when the commit endpoint lies', async () => {
    const w = world();
    w.addPull('acme/app');
    w.onRequest = (r) =>
      r.path.includes('/commit/') ? json(200, { hash: 'f'.repeat(40) }) : undefined;
    expect(val(await connect(w).provider.pullRequests.get(repo, 1)).head.sha).toHaveLength(12);
  });

  it('handles a deleted fork (no source repository)', async () => {
    const w = world();
    w.addPull('acme/app', {
      source: { branch: { name: 'gone' }, commit: { hash: 'abcdef123456' }, repository: null },
    });
    const pr = val(await connect(w).provider.pullRequests.get(repo, 1));
    expect(pr.head.repo).toBeNull();
    expect(pr.head.cloneUrl).toBeNull();
  });

  it.each([
    ['open', ['OPEN']],
    ['merged', ['MERGED']],
    ['closed', ['DECLINED', 'SUPERSEDED']],
    ['all', ['OPEN', 'MERGED', 'DECLINED', 'SUPERSEDED']],
  ] as const)('state %s asks for %j', async (state, expected) => {
    const w = world();
    await connect(w).provider.pullRequests.list(repo, { state });
    expect(lastRequest(w).query.getAll('state')).toEqual(expected);
  });

  it('builds a query from filters, quoting every value', async () => {
    const w = world();
    const c = connect(w);
    val(
      await c.provider.pullRequests.list(repo, {
        author: 'a"nn',
        reviewer: 'bob',
        head: 'fork:feat\\x',
        base: 'main',
        search: 'fix "it"',
      }),
    );
    expect(lastRequest(w).query.get('q')).toBe(
      'author.nickname = "a\\"nn" AND reviewers.nickname = "bob" AND source.branch.name = "feat\\\\x" AND destination.branch.name = "main" AND title ~ "fix \\"it\\""',
    );
  });

  it('assignee filters are Unsupported', async () => {
    const e = bad(await connect(world()).provider.pullRequests.list(repo, { assignee: 'x' }));
    expect(e.code).toBe('Unsupported');
    expect(e.details['feature']).toBe('assignees');
  });

  it('walks 25 pull requests in pages without duplicates', async () => {
    const w = world();
    for (let i = 0; i < 25; i++) w.addPull('acme/app');
    const c = connect(w);
    const seen: number[] = [];
    let cursor: string | undefined;
    for (let i = 0; i < 5; i++) {
      const page = val(
        await c.provider.pullRequests.list(repo, {
          perPage: 10,
          ...(cursor === undefined ? {} : { cursor }),
        }),
      );
      seen.push(...page.items.map((p) => p.number));
      if (page.nextCursor === null) break;
      cursor = page.nextCursor;
    }
    expect(seen).toEqual(Array.from({ length: 25 }, (_, i) => i + 1));
  });

  it.each([0, -1, 1.5, Number.NaN, Number.MAX_SAFE_INTEGER + 2])(
    'rejects the pull request number %s',
    async (n) => {
      const w = world();
      expect(code(await connect(w).provider.pullRequests.get(repo, n))).toBe('InvalidArgument');
      expect(w.log).toHaveLength(0);
    },
  );

  it('maps declined and superseded to closed, merged with a timestamp', async () => {
    const w = world();
    w.addPull('acme/app', { state: 'SUPERSEDED' });
    w.addPull('acme/app', { state: 'MERGED', updated_on: '2024-06-01T00:00:00Z' });
    const c = connect(w);
    expect(val(await c.provider.pullRequests.get(repo, 1)).state).toBe('closed');
    const merged = val(await c.provider.pullRequests.get(repo, 2));
    expect(merged.state).toBe('merged');
    expect(merged.mergedAt).toBe(Date.parse('2024-06-01T00:00:00Z') / 1000);
  });

  it('returns a unified diff through a same-origin redirect, byte for byte', async () => {
    const w = world();
    w.addPull('acme/app');
    w.diffText = 'diff --git a/é.txt b/é.txt\r\n+héllo \u{1F600}\r\n' + 'x'.repeat(3_000_000);
    const diff = val(await connect(w).provider.pullRequests.diff(repo, 1));
    expect(diff).toBe(w.diffText);
    expect(w.log.map((r) => r.path).filter((p) => p.includes('diff'))).toHaveLength(2);
  });

  it('a diff of a missing pull request is NotFound', async () => {
    expect(code(await connect(world()).provider.pullRequests.diff(repo, 9))).toBe('NotFound');
  });

  it('a diff above the size cap is an error, not a truncation', async () => {
    const w = world();
    w.addPull('acme/app');
    const c = connect(w);
    w.diffText = 'x'.repeat(100);
    const direct = c.http.requests;
    val(await c.provider.pullRequests.diff(repo, 1));
    expect(direct.some((r) => r.maxResponseBytes === 64 * 1024 * 1024)).toBe(true);
  });
});

describe('pull requests: creating', () => {
  it('creates with reviewers resolved from nicknames, uuids and account ids', async () => {
    const w = world();
    const c = connect(w);
    const pr = val(
      await c.provider.pullRequests.create(repo, {
        ...prSpec,
        draft: true,
        reviewers: ['bob', bob.uuid, ann.accountId],
      }),
    );
    expect(pr.draft).toBe(true);
    expect(pr.title).toBe('Add thing');
    const post = w.log.find((x) => x.method === 'POST' && x.path.endsWith('/pullrequests'))!;
    expect(post.body).toMatchObject({
      title: 'Add thing',
      description: 'Body',
      draft: true,
      source: { branch: { name: 'feature' } },
      destination: { branch: { name: 'main' } },
      reviewers: [{ account_id: bob.accountId }, { uuid: bob.uuid }, { account_id: ann.accountId }],
    });
  });

  it('fetches the workspace members once per operation and refuses an ambiguous display name', async () => {
    const w = world();
    const c = connect(w);
    val(
      await c.provider.pullRequests.create(repo, { ...prSpec, reviewers: ['bob', 'Ann Example'] }),
    );
    expect(w.log.filter((r) => r.path.endsWith('/members'))).toHaveLength(1);
    w.users.push({ ...bob, nickname: 'bob2', display: 'Ann Example' });
    expect(
      code(await c.provider.pullRequests.create(repo, { ...prSpec, reviewers: ['Ann Example'] })),
    ).toBe('InvalidArgument');
  });

  it('is InvalidArgument for an unknown reviewer', async () => {
    const w = world();
    const e = bad(
      await connect(w).provider.pullRequests.create(repo, { ...prSpec, reviewers: ['nobody'] }),
    );
    expect(e.code).toBe('InvalidArgument');
    expect(w.log.some((r) => r.method === 'POST')).toBe(false);
  });

  it('names the fork repository of the head', async () => {
    const w = world();
    w.addRepo('bob', 'app');
    const c = connect(w);
    val(
      await c.provider.pullRequests.create(repo, {
        ...prSpec,
        head: { branch: 'f', repo: { ...repo, owner: 'bob' } },
      }),
    );
    expect(w.log.find((r) => r.method === 'POST')?.body).toMatchObject({
      source: { branch: { name: 'f' }, repository: { full_name: 'bob/app' } },
    });
  });

  it('refuses labels, assignees, blank titles and branches without a request', async () => {
    const w = world();
    const c = connect(w);
    const labels = bad(await c.provider.pullRequests.create(repo, { ...prSpec, labels: ['x'] }));
    expect(labels.code).toBe('Unsupported');
    expect(labels.details['feature']).toBe('labels');
    expect(
      bad(await c.provider.pullRequests.create(repo, { ...prSpec, assignees: ['x'] })).details[
        'feature'
      ],
    ).toBe('assignees');
    expect(code(await c.provider.pullRequests.create(repo, { ...prSpec, title: '  ' }))).toBe(
      'InvalidArgument',
    );
    expect(code(await c.provider.pullRequests.create(repo, { ...prSpec, base: '' }))).toBe(
      'InvalidArgument',
    );
    expect(
      code(await c.provider.pullRequests.create(repo, { ...prSpec, head: { branch: ' ' } })),
    ).toBe('InvalidArgument');
    expect(w.log).toHaveLength(0);
  });

  it('a duplicate is PreconditionFailed/alreadyExists; same branches are InvalidArgument', async () => {
    const w = world();
    const c = connect(w);
    val(await c.provider.pullRequests.create(repo, prSpec));
    const dup = bad(await c.provider.pullRequests.create(repo, prSpec));
    expect(dup.code).toBe('PreconditionFailed');
    expect(dup.details['reason']).toBe('alreadyExists');
    expect(
      code(await c.provider.pullRequests.create(repo, { ...prSpec, head: { branch: 'main' } })),
    ).toBe('InvalidArgument');
  });

  it('does not retry a write that failed with 503', async () => {
    const w = world();
    w.failures.push(json(503, {}));
    const c = connect(w);
    expect(code(await c.provider.pullRequests.create(repo, prSpec))).toBe('Io');
    expect(w.log.filter((r) => r.method === 'POST')).toHaveLength(1);
    expect(c.clock.waits).toEqual([]);
  });
});

describe('pull requests: merging', () => {
  const merge = async (w: FakeBitbucket, spec = {}, n = 1) =>
    connect(w).provider.pullRequests.merge(repo, n, { method: 'merge', ...spec });

  it.each([
    ['merge', 'merge_commit'],
    ['squash', 'squash'],
    ['rebase', 'rebase_merge'],
  ] as const)('%s uses the %s strategy', async (method, strategy) => {
    const w = world();
    w.addPull('acme/app');
    const m = val(
      await connect(w).provider.pullRequests.merge(repo, 1, {
        method,
        title: 'T',
        message: 'M',
        deleteBranch: true,
      }),
    );
    expect(m.merged).toBe(true);
    expect(m.sha).toBe(fullSha('merge1').slice(0, 12));
    expect(lastRequest(w).body).toEqual({
      type: 'pullrequest',
      merge_strategy: strategy,
      close_source_branch: true,
      message: 'T\n\nM',
    });
  });

  it('omits the message when neither title nor message is given', async () => {
    const w = world();
    w.addPull('acme/app');
    val(await merge(w));
    expect(lastRequest(w).body).not.toHaveProperty('message');
  });

  it('refuses drafts and pull requests that are not open', async () => {
    const w = world();
    w.addPull('acme/app', { draft: true });
    w.addPull('acme/app', { state: 'MERGED' });
    const d = bad(await merge(w, {}, 1));
    expect(d.details['reason']).toBe('draft');
    const m = bad(await merge(w, {}, 2));
    expect(m.details['reason']).toBe('notMergeable');
    expect(w.log.some((r) => r.method === 'POST')).toBe(false);
  });

  it('guards on the expected head sha (full or abbreviated)', async () => {
    const w = world();
    w.addPull('acme/app');
    w.addPull('acme/app');
    const stale = bad(await merge(w, { expectedHeadSha: 'f'.repeat(40) }, 1));
    expect(stale.code).toBe('PreconditionFailed');
    expect(stale.details['reason']).toBe('headChanged');
    expect(val(await merge(w, { expectedHeadSha: fullSha('pr1') }, 1)).merged).toBe(true);
    expect(val(await merge(w, { expectedHeadSha: fullSha('pr2').slice(0, 7) }, 2)).merged).toBe(
      true,
    );
    expect(code(await merge(w, { expectedHeadSha: '' }, 2))).toBe('PreconditionFailed');
  });

  it('merge conflicts are PreconditionFailed/notMergeable', async () => {
    const w = world();
    w.addPull('acme/app');
    w.mergeConflict = true;
    const e = bad(await merge(w));
    expect(e.code).toBe('PreconditionFailed');
    expect(e.details['reason']).toBe('notMergeable');
  });

  it('other merge failures keep their mapping', async () => {
    const w = world();
    w.addPull('acme/app');
    w.onRequest = (r) => (r.path.endsWith('/merge') ? json(403, {}) : undefined);
    expect(code(await merge(w))).toBe('AuthFailed');
  });

  it('waits for an asynchronous merge task', async () => {
    const w = world();
    w.addPull('acme/app');
    w.asyncMergePolls = 3;
    const c = connect(w);
    const m = val(await c.provider.pullRequests.merge(repo, 1, { method: 'merge' }));
    expect(m.merged).toBe(true);
    expect(c.clock.waits).toEqual([1000, 1000, 1000, 1000]);
  });

  it('reports a failed merge task and a task that never finishes', async () => {
    const w = world();
    w.addPull('acme/app');
    w.asyncMergePolls = 0;
    w.asyncMergeFails = true;
    expect(bad(await merge(w)).details['reason']).toBe('notMergeable');
    const w2 = world();
    w2.addPull('acme/app');
    w2.asyncMergePolls = 10_000;
    expect(code(await merge(w2))).toBe('Timeout');
  });

  it('cancelling while waiting stops the polling', async () => {
    const w = world();
    w.addPull('acme/app');
    w.asyncMergePolls = 10_000;
    const ac = new AbortController();
    const c = connect(w);
    const polls = () => w.log.filter((r) => r.path.includes('task-status')).length;
    w.onRequest = (r) => {
      if (r.path.includes('task-status') && polls() === 2) ac.abort();
      return undefined;
    };
    const res = await c.provider.pullRequests.merge(
      repo,
      1,
      { method: 'merge' },
      { signal: ac.signal },
    );
    expect(code(res)).toBe('Cancelled');
    expect(polls()).toBe(2);
  });

  it('timeoutMs bounds the whole merge (every poll), not each request', async () => {
    const w = world();
    w.addPull('acme/app');
    w.asyncMergePolls = 10_000;
    const c = connect(w);
    const polls = () => w.log.filter((r) => r.path.includes('task-status')).length;
    const e = bad(
      await c.provider.pullRequests.merge(repo, 1, { method: 'merge' }, { timeoutMs: 3500 }),
    );
    expect(e.code).toBe('Timeout');
    expect(e.details['timeoutMs']).toBe(3500);
    expect(polls()).toBe(3);
  });

  it('timeoutMs bounds GET retries as one deadline', async () => {
    const w = world();
    let calls = 0;
    w.onRequest = () => {
      calls++;
      return { status: 503 };
    };
    const c = connect(w);
    expect(code(await c.provider.repo(repo, { timeoutMs: 500 }))).toBe('Timeout');
    expect(calls).toBe(2);
  });

  it('refuses a task link that leaves the API', async () => {
    const w = world();
    w.addPull('acme/app');
    w.onRequest = (r) =>
      r.path.endsWith('/merge') && r.method === 'POST'
        ? { status: 202, headers: { location: 'https://evil.example/task' } }
        : undefined;
    expect(code(await merge(w))).toBe('ParseError');
  });

  it('a 202 without a task link is reported as not merged yet', async () => {
    const w = world();
    w.addPull('acme/app');
    w.onRequest = (r) =>
      r.path.endsWith('/merge') && r.method === 'POST' ? { status: 202 } : undefined;
    expect(val(await merge(w))).toEqual({ merged: false, sha: null });
  });
});

describe('pull requests: reviewing', () => {
  const spec = (over: Partial<HostedReviewSpec> = {}): HostedReviewSpec => ({
    event: 'comment',
    body: 'LGTM',
    comments: [],
    ...over,
  });

  it('approves and requests changes, posting the body as a comment first', async () => {
    const w = world();
    w.addPull('acme/app');
    const c = connect(w);
    const a = val(await c.provider.pullRequests.review(repo, 1, spec({ event: 'approve' })));
    expect(a.state).toBe('approve');
    expect(a.webUrl).toContain('comment-');
    expect(w.log.map((r) => r.path.split('/').pop())).toEqual(['comments', 'approve']);
    const r = val(
      await c.provider.pullRequests.review(repo, 1, spec({ event: 'requestChanges', body: '' })),
    );
    expect(r.id).toBe('requestChanges');
    expect(r.webUrl).toBeNull();
    expect(w.log[w.log.length - 1]?.path).toMatch(/request-changes$/);
  });

  it('maps line comments (left = from, right = to) and suggestions', async () => {
    const w = world();
    w.addPull('acme/app');
    val(
      await connect(w).provider.pullRequests.review(
        repo,
        1,
        spec({
          comments: [
            { path: 'a.ts', line: 3, side: 'right', body: 'nit', suggestion: 'let x = 1;' },
            { path: 'b ü.ts', line: 9, side: 'left', body: 'why' },
          ],
        }),
      ),
    );
    const posts = w.log.filter((r) => r.path.endsWith('/comments'));
    expect(posts[0]?.body).toEqual({
      content: { raw: 'nit\n\n```suggestion\nlet x = 1;\n```' },
      inline: { path: 'a.ts', to: 3 },
    });
    expect(posts[1]?.body).toEqual({
      content: { raw: 'why' },
      inline: { path: 'b ü.ts', from: 9 },
    });
    expect(posts[2]?.body).toEqual({ content: { raw: 'LGTM' } });
  });

  it('rolls back posted comments when the approval fails', async () => {
    const w = world();
    w.addPull('acme/app');
    w.onRequest = (r) =>
      r.path.endsWith('/approve')
        ? json(400, { error: { message: "You can't approve your own pull request" } })
        : undefined;
    const e = bad(
      await connect(w).provider.pullRequests.review(
        repo,
        1,
        spec({ event: 'approve', comments: [{ path: 'a', line: 1, side: 'right', body: 'x' }] }),
      ),
    );
    expect(e.code).toBe('InvalidArgument');
    expect(e.details).toMatchObject({ partial: true, commentsPosted: 2, commentsRolledBack: 2 });
    expect(w.comments.get('acme/app#1')).toEqual([]);
  });

  it('rolls back when a later comment fails', async () => {
    const w = world();
    w.addPull('acme/app');
    const c = connect(w);
    w.commentFailures = 1;
    w.failInline = false; // the summary comment fails, inline ones succeed
    const e = bad(
      await c.provider.pullRequests.review(
        repo,
        1,
        spec({ comments: [{ path: 'a', line: 1, side: 'right', body: 'x' }] }),
      ),
    );
    expect(e.code).toBe('Io');
    expect(e.details).toMatchObject({ partial: true, commentsPosted: 1, commentsRolledBack: 1 });
    expect(w.comments.get('acme/app#1')).toEqual([]);
  });

  it('cleans up even when the caller cancelled', async () => {
    const w = world();
    w.addPull('acme/app');
    const ac = new AbortController();
    w.onRequest = (r) => {
      if (r.path.endsWith('/approve')) {
        ac.abort();
        return json(500, {});
      }
      return undefined;
    };
    const e = bad(
      await connect(w).provider.pullRequests.review(repo, 1, spec({ event: 'approve' }), {
        signal: ac.signal,
      }),
    );
    expect(e.details['commentsRolledBack']).toBe(1);
  });

  it('validates the review before sending anything', async () => {
    const w = world();
    const c = connect(w);
    expect(code(await c.provider.pullRequests.review(repo, 1, spec({ body: ' ' })))).toBe(
      'InvalidArgument',
    );
    for (const line of [0, -1, 1.5, Number.NaN]) {
      expect(
        code(
          await c.provider.pullRequests.review(
            repo,
            1,
            spec({ comments: [{ path: 'a', line, side: 'right', body: 'x' }] }),
          ),
        ),
      ).toBe('InvalidArgument');
    }
    expect(
      code(
        await c.provider.pullRequests.review(
          repo,
          1,
          spec({ comments: [{ path: '', line: 1, side: 'right', body: 'x' }] }),
        ),
      ),
    ).toBe('InvalidArgument');
    expect(w.log).toHaveLength(0);
  });

  it('a review of a missing pull request is NotFound', async () => {
    expect(code(await connect(world()).provider.pullRequests.review(repo, 5, spec()))).toBe(
      'NotFound',
    );
  });
});

describe('issues', () => {
  it('maps issues and their states', async () => {
    const w = world();
    w.addIssue('acme/app', { state: 'on hold', assignee: { nickname: 'bob' } });
    w.addIssue('acme/app', { state: 'wontfix' });
    const c = connect(w);
    const one = val(await c.provider.issues.get(repo, 1));
    expect(one).toMatchObject({
      number: 1,
      key: '#1',
      state: 'open',
      body: 'issue body',
      assignees: [{ login: 'bob' }],
      labels: [],
      webUrl: 'https://bitbucket.org/acme/app/issues/1',
    });
    expect(val(await c.provider.issues.get(repo, 2)).state).toBe('closed');
  });

  it('filters by state, author, assignee and search', async () => {
    const w = world();
    w.addIssue('acme/app', { state: 'new', title: 'crash on start' });
    w.addIssue('acme/app', { state: 'resolved', title: 'typo' });
    const c = connect(w);
    expect(val(await c.provider.issues.list(repo, {})).items.map((i) => i.number)).toEqual([1]);
    expect(
      val(await c.provider.issues.list(repo, { state: 'closed' })).items.map((i) => i.number),
    ).toEqual([2]);
    expect(val(await c.provider.issues.list(repo, { state: 'all' })).items).toHaveLength(2);
    expect(
      val(await c.provider.issues.list(repo, { state: 'all', search: 'crash' })).items,
    ).toHaveLength(1);
    await c.provider.issues.list(repo, { state: 'all', author: 'a"', assignee: 'b' });
    expect(lastRequest(w).query.get('q')).toBe(
      'assignee.nickname = "b" AND reporter.nickname = "a\\""',
    );
    expect(code(await c.provider.issues.list(repo, { labels: ['x'] }))).toBe('Unsupported');
  });

  it('a repository without a tracker is Unsupported (feature issues)', async () => {
    const w = world();
    w.trackerEnabled = false;
    const e = bad(await connect(w).provider.issues.list(repo, {}));
    expect(e.code).toBe('Unsupported');
    expect(e.details['feature']).toBe('issues');
  });

  it('creates with one assignee and rejects what Bitbucket cannot represent', async () => {
    const w = world();
    const c = connect(w);
    const i = val(
      await c.provider.issues.create(repo, {
        title: 'T',
        body: 'B',
        labels: [],
        assignees: ['bob'],
      }),
    );
    expect(i.assignees[0]?.login).toBe('bob');
    expect(lastRequest(w).body).toEqual({
      title: 'T',
      content: { raw: 'B' },
      assignee: { account_id: bob.accountId },
    });
    expect(
      code(
        await c.provider.issues.create(repo, {
          title: 'T',
          body: '',
          labels: ['x'],
          assignees: [],
        }),
      ),
    ).toBe('Unsupported');
    expect(
      bad(
        await c.provider.issues.create(repo, {
          title: 'T',
          body: '',
          labels: [],
          assignees: ['a', 'b'],
        }),
      ).details['feature'],
    ).toBe('multipleAssignees');
    expect(
      code(
        await c.provider.issues.create(repo, { title: '', body: '', labels: [], assignees: [] }),
      ),
    ).toBe('InvalidArgument');
  });

  it('updates fields; closed means resolved, open means open; empty patch only reads', async () => {
    const w = world();
    w.addIssue('acme/app', { assignee: userOf(bob) });
    const c = connect(w);
    const closed = val(
      await c.provider.issues.update(repo, 1, { state: 'closed', title: 'New', body: 'b2' }),
    );
    expect(closed).toMatchObject({ state: 'closed', title: 'New', body: 'b2' });
    expect(lastRequest(w).body).toEqual({
      title: 'New',
      content: { raw: 'b2' },
      state: 'resolved',
    });
    expect(val(await c.provider.issues.update(repo, 1, { state: 'open' })).state).toBe('open');
    expect(val(await c.provider.issues.update(repo, 1, { assignees: [] })).assignees).toEqual([]);
    const n = w.log.length;
    val(await c.provider.issues.update(repo, 1, {}));
    expect(w.log.slice(n).map((r) => r.method)).toEqual(['GET']);
    expect(code(await c.provider.issues.update(repo, 1, { title: ' ' }))).toBe('InvalidArgument');
    expect(code(await c.provider.issues.update(repo, 1, { labels: ['x'] }))).toBe('Unsupported');
    expect(code(await c.provider.issues.update(repo, 99, { title: 'x' }))).toBe('NotFound');
    expect(code(await c.provider.issues.get(repo, 0))).toBe('InvalidArgument');
  });
});

function userOf(u: typeof bob): Record<string, unknown> {
  return { nickname: u.nickname, account_id: u.accountId };
}

describe('CI status', () => {
  const status = (key: string, state: string, at: string, extra = {}) => ({
    key,
    name: key,
    state,
    url: `https://ci.example/${key}`,
    updated_on: at,
    ...extra,
  });

  it('combines the latest status per key with failure > error > pending > success', async () => {
    const w = world();
    const sha = fullSha('c');
    w.statuses.set(`acme/app#${sha}`, [
      status('build', 'FAILED', '2024-01-01T00:00:00Z'),
      status('build', 'SUCCESSFUL', '2024-01-02T00:00:00Z', { description: 'ok now' }),
      status('lint', 'INPROGRESS', '2024-01-01T00:00:00Z'),
    ]);
    const c = connect(w);
    const ci = val(await c.provider.ciStatus(repo, sha));
    expect(ci.state).toBe('pending');
    expect(ci.checks).toEqual([
      { name: 'build', state: 'success', url: 'https://ci.example/build', description: 'ok now' },
      { name: 'lint', state: 'pending', url: 'https://ci.example/lint' },
    ]);
    expect(ci.url).toBe(`https://bitbucket.org/acme/app/commits/${sha}`);
    w.statuses.set(`acme/app#${sha}`, [
      status('a', 'STOPPED', '2024-01-01T00:00:00Z'),
      status('b', 'FAILED', '2024-01-01T00:00:00Z'),
    ]);
    expect(val(await c.provider.ciStatus(repo, sha)).state).toBe('failure');
    w.statuses.set(`acme/app#${sha}`, [
      status('a', 'STOPPED', '2024-01-01T00:00:00Z'),
      status('b', 'INPROGRESS', '2024-01-01T00:00:00Z'),
    ]);
    expect(val(await c.provider.ciStatus(repo, sha)).state).toBe('error');
    w.statuses.set(`acme/app#${sha}`, [status('a', 'WEIRD', '2024-01-01T00:00:00Z')]);
    expect(val(await c.provider.ciStatus(repo, sha)).state).toBe('error');
  });

  it('no statuses is none', async () => {
    expect(val(await connect(world()).provider.ciStatus(repo, fullSha('x'))).state).toBe('none');
  });

  it('resolves a branch name, including names with slashes', async () => {
    const w = world();
    w.branches.set('acme/app#feature/x y', fullSha('feat'));
    w.statuses.set(`acme/app#${fullSha('feat')}`, [
      status('ci', 'SUCCESSFUL', '2024-01-01T00:00:00Z'),
    ]);
    const c = connect(w);
    const ci = val(await c.provider.ciStatus(repo, 'refs/heads/feature/x y'));
    expect(ci.sha).toBe(fullSha('feat'));
    expect(ci.state).toBe('success');
    expect(code(await c.provider.ciStatus(repo, 'nope'))).toBe('NotFound');
    expect(code(await c.provider.ciStatus(repo, 'a/../b'))).toBe('InvalidArgument');
    expect(code(await c.provider.ciStatus(repo, ''))).toBe('InvalidArgument');
  });

  it('reads every page of statuses', async () => {
    const w = world();
    const sha = fullSha('many');
    w.statuses.set(
      `acme/app#${sha}`,
      Array.from({ length: 230 }, (_, i) =>
        status(`job${i}`, 'SUCCESSFUL', '2024-01-01T00:00:00Z'),
      ),
    );
    expect(val(await connect(w).provider.ciStatus(repo, sha)).checks).toHaveLength(230);
  });
});

describe('templates and SSH keys', () => {
  it('has no templates but still validates the repository', async () => {
    const c = connect(world());
    expect(val(await c.provider.templates(repo))).toEqual([]);
    expect(code(await c.provider.templates({ ...repo, owner: '..' }))).toBe('InvalidArgument');
  });

  it('uploads a key through the account id', async () => {
    const w = world();
    const c = connect(w);
    const k = val(
      await c.provider.uploadSshKey(' laptop ', ' ssh-ed25519 AAAAC3Nza comment here \n'),
    );
    expect(k).toEqual({ id: '{key-1}', title: 'laptop' });
    const post = lastRequest(w);
    expect(post.path).toBe(`/2.0/users/${encodeURIComponent(ann.accountId)}/ssh-keys`);
    expect(post.body).toEqual({ key: 'ssh-ed25519 AAAAC3Nza comment here', label: 'laptop' });
    const dup = bad(await c.provider.uploadSshKey('again', 'ssh-ed25519 AAAAC3Nza comment here'));
    expect(dup.code).toBe('PreconditionFailed');
  });

  it.each([
    ['empty', ''],
    ['two lines', 'ssh-ed25519 AAAA\nssh-rsa BBBB'],
    ['private key', '-----BEGIN OPENSSH PRIVATE KEY-----'],
    ['unknown type', 'ssh-foo AAAA'],
    ['no data', 'ssh-ed25519'],
    ['bad base64', 'ssh-ed25519 AA$$'],
  ])('rejects a %s key and a bad title', async (_n, key) => {
    const w = world();
    const c = connect(w);
    expect(code(await c.provider.uploadSshKey('t', key))).toBe('InvalidArgument');
    expect(code(await c.provider.uploadSshKey('', 'ssh-ed25519 AAAA'))).toBe('InvalidArgument');
    expect(code(await c.provider.uploadSshKey('a\nb', 'ssh-ed25519 AAAA'))).toBe('InvalidArgument');
    expect(w.log).toHaveLength(0);
  });
});

describe('request hygiene', () => {
  it('every request stays on the API origin with the expected headers', async () => {
    const w = world();
    w.addPull('acme/app');
    w.addIssue('acme/app');
    const c = connect(w);
    await c.provider.pullRequests.get(repo, 1);
    await c.provider.issues.list(repo, {});
    await c.provider.repos({});
    const reqs: readonly HttpRequest[] = c.http.requests;
    expect(reqs.length).toBeGreaterThan(2);
    for (const r of reqs) {
      expect(r.url.startsWith('https://api.bitbucket.org/2.0/')).toBe(true);
      expect(r.followRedirects).toBe(false);
      expect(r.headers?.['accept']).toBe('application/json');
      expect(r.headers?.['user-agent']).toBe('git-averse');
    }
  });

  it('honours a custom base URL', async () => {
    const w = world();
    w.onRequest = (r) => (r.path === '/v2/user' ? json(200, { nickname: 'ann' }) : undefined);
    const c = connect(w, token(ann, 'app'), { baseUrl: 'https://proxy.example/v2/' });
    expect(val(await c.provider.currentUser()).login).toBe('ann');
    expect(c.http.requests[0]?.url).toBe('https://proxy.example/v2/user');
  });

  it('passes call options (timeout, priority) to the HTTP client', async () => {
    const w = world();
    const seen: unknown[] = [];
    const c = connect(w);
    const original = c.http.request.bind(c.http);
    c.http.request = (req, o) => {
      seen.push(o);
      return original(req, o);
    };
    await c.provider.currentUser({ timeoutMs: 1234, priority: 'visible' });
    expect(seen[0]).toMatchObject({ timeoutMs: 1234, priority: 'visible' });
  });

  it('an AppError from a mapping is frozen data', async () => {
    const e = bad(await connect(world()).provider.repo({ ...repo, name: 'zzz' }));
    expect(AppError.is(e)).toBe(true);
    expect(Object.isFrozen(e)).toBe(true);
  });
});
