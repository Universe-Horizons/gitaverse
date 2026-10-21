import { describe, expect, it } from 'vitest';

import { collectionId, forkId, projectId, repoId } from './__fixtures__/fake-azure.js';
import { makeHarness, must, repo } from './__fixtures__/harness.js';
import { validateRepoName } from './repos.js';

const code = (r: { ok: boolean; error?: { code: string } }): string =>
  r.ok ? 'ok' : (r.error?.code ?? '?');
const reason = (r: { ok: boolean; error?: { details: Record<string, unknown> } }): unknown =>
  r.ok ? undefined : r.error?.details['reason'];

describe('repo', () => {
  it('maps a repository, with credentials stripped from the clone URL', async () => {
    const h = makeHarness();
    const r = must(await h.provider.repo(repo));
    expect(r).toMatchObject({
      id: { host: 'dev.azure.com', owner: 'acme/Web', name: 'app' },
      private: true,
      fork: false,
      parent: null,
      defaultBranch: 'main',
      webUrl: 'https://dev.azure.com/acme/Web/_git/app',
      httpsCloneUrl: 'https://dev.azure.com/acme/Web/_git/app',
      sshCloneUrl: 'git@ssh.dev.azure.com:v3/acme/Web/app',
    });
  });

  it('knows forks and their parent', async () => {
    const h = makeHarness();
    const r = must(await h.provider.repo({ ...repo, name: 'app-fork' }));
    expect(r.fork).toBe(true);
    expect(r.parent).toEqual({ host: 'dev.azure.com', owner: 'acme/Web', name: 'app' });
  });

  it('reports missing repositories and wrong projects as NotFound', async () => {
    const h = makeHarness();
    expect(code(await h.provider.repo({ ...repo, name: 'nope' }))).toBe('NotFound');
    expect(code(await h.provider.repo({ ...repo, owner: 'acme/Nope' }))).toBe('NotFound');
  });

  it('rejects owners that are not organization/project', async () => {
    const h = makeHarness();
    expect(code(await h.provider.repo({ ...repo, owner: 'acme' }))).toBe('InvalidArgument');
    expect(h.http.requests).toHaveLength(0);
  });
});

describe('repos', () => {
  it('lists the repositories of an organization, sorted, with the project in the owner', async () => {
    const h = makeHarness();
    const page = must(await h.provider.repos({ owner: 'acme' }));
    expect(page.items.map((r) => `${r.id.owner}/${r.id.name}`)).toEqual([
      'acme/Web/app',
      'acme/Web/app-fork',
    ]);
    expect(page.nextCursor).toBeNull();
    expect(h.azure.log[0]?.path).toBe('/acme/_apis/git/repositories');
  });

  it('lists the repositories of one project', async () => {
    const h = makeHarness();
    must(await h.provider.repos({ owner: 'acme/Web' }));
    expect(h.azure.log[0]?.path).toBe('/acme/Web/_apis/git/repositories');
  });

  it('enumerates the user organizations when no owner is given', async () => {
    const h = makeHarness();
    const page = must(await h.provider.repos({ affiliation: 'member' }));
    expect(page.items).toHaveLength(2);
    expect(h.azure.log.map((l) => l.path)).toEqual([
      '/_apis/connectionData',
      '/_apis/accounts',
      '/acme/_apis/git/repositories',
    ]);
    expect(h.azure.log[1]?.query.get('memberId')).toBe('55555555-5555-4555-8555-555555555555');
  });

  it('skips organizations the token cannot read but fails on other errors', async () => {
    const h = makeHarness();
    h.azure.inject(
      (_m, p) => p === '/_apis/accounts',
      () => ({
        status: 200,
        body: JSON.stringify({ value: [{ accountName: 'locked' }, { accountName: 'acme' }] }),
      }),
    );
    h.azure.inject(
      (_m, p) => p === '/locked/_apis/git/repositories',
      () => ({ status: 401, body: '{"message":"no"}' }),
    );
    expect(must(await h.provider.repos({})).items).toHaveLength(2);
    const e = makeHarness();
    e.azure.inject(
      (_m, p) => p === '/acme/_apis/git/repositories',
      () => ({ status: 500, body: '{"message":"boom"}' }),
    );
    e.azure.inject(
      (_m, p) => p === '/acme/_apis/git/repositories',
      () => ({ status: 500, body: '{"message":"boom"}' }),
      false,
    );
    expect(code(await e.provider.repos({}))).toBe('Io');
  });

  it('filters by search text and pages with a cursor', async () => {
    const h = makeHarness();
    expect(
      must(await h.provider.repos({ owner: 'acme', search: 'FORK' })).items.map((r) => r.id.name),
    ).toEqual(['app-fork']);
    const first = must(await h.provider.repos({ owner: 'acme', perPage: 1 }));
    expect(first.items).toHaveLength(1);
    expect(first.nextCursor).toBe('skip:1');
    const second = must(await h.provider.repos({ owner: 'acme', perPage: 1, cursor: 'skip:1' }));
    expect(second.items[0]?.id.name).toBe('app-fork');
    expect(second.nextCursor).toBeNull();
    expect(code(await h.provider.repos({ owner: 'acme', cursor: 'bogus' }))).toBe(
      'InvalidArgument',
    );
  });

  it('rejects malformed owners and refuses anonymous enumeration', async () => {
    const h = makeHarness();
    for (const owner of ['a/b/c', 'acme/', '/Web'])
      expect(code(await h.provider.repos({ owner }))).toBe('InvalidArgument');
    expect(code(await h.make({ token: null }).repos({}))).toBe('AuthFailed');
  });

  it('enumerates collections on Azure DevOps Server', async () => {
    const h = makeHarness();
    h.http.route(
      (r) => r.url.startsWith('https://tfs.example.com/tfs/'),
      (r) =>
        h.azure.handler({
          ...r,
          url: r.url.replace('https://tfs.example.com/tfs', 'https://dev.azure.com'),
        }),
    );
    const server = h.make({ host: 'tfs.example.com', baseUrl: 'https://tfs.example.com/tfs/' });
    const page = must(await server.repos({}));
    expect(page.items[0]?.id.host).toBe('tfs.example.com');
    expect(
      h.http.requests.some((r) =>
        r.url.startsWith('https://tfs.example.com/tfs/_apis/projectCollections'),
      ),
    ).toBe(true);
  });
});

describe('forks', () => {
  it('lists forks using the collection id', async () => {
    const h = makeHarness();
    const page = must(await h.provider.forks.list(repo));
    expect(page.items.map((r) => r.id.name)).toEqual(['app-fork']);
    expect(h.azure.log.at(-1)?.path).toBe(
      `/acme/Web/_apis/git/repositories/app/forks/${collectionId}`,
    );
  });

  it('creates a fork in the same project by default, with the parent repository', async () => {
    const h = makeHarness();
    const fork = must(await h.provider.forks.create(repo, { name: 'my-fork' }));
    expect(fork.id.name).toBe('my-fork');
    const body = h.azure.log.find((l) => l.method === 'POST')?.body;
    expect(body).toEqual({
      name: 'my-fork',
      project: { id: projectId },
      parentRepository: { id: repoId, project: { id: projectId } },
    });
  });

  it('accepts a project name or organization/project as target and forbids other organizations', async () => {
    const h = makeHarness();
    must(await h.provider.forks.create(repo, { owner: 'acme/Web', name: 'f1' }));
    must(await h.provider.forks.create(repo, { owner: 'Web', name: 'f2' }));
    expect(code(await h.provider.forks.create(repo, { owner: 'other/Web' }))).toBe(
      'InvalidArgument',
    );
    expect(code(await h.provider.forks.create(repo, { owner: 'a/b/c' }))).toBe('InvalidArgument');
    expect(code(await h.provider.forks.create(repo, { owner: 'Missing', name: 'f3' }))).toBe(
      'NotFound',
    );
  });

  it('defaults the fork name to the repository name, which then collides', async () => {
    const h = makeHarness();
    expect(reason(await h.provider.forks.create(repo, {}))).toBe('alreadyExists');
  });

  it('validates the name before any request', async () => {
    const h = makeHarness();
    expect(code(await h.provider.forks.create(repo, { name: 'bad/name' }))).toBe('InvalidArgument');
    expect(h.http.requests).toHaveLength(0);
  });
});

describe('createRepo', () => {
  const spec = { name: 'fresh', owner: 'acme/Web', private: true };

  it('creates an empty repository in the project', async () => {
    const h = makeHarness();
    const r = must(await h.provider.createRepo(spec));
    expect(r.id).toEqual({ host: 'dev.azure.com', owner: 'acme/Web', name: 'fresh' });
    expect(h.azure.log.find((l) => l.method === 'POST')?.body).toEqual({
      name: 'fresh',
      project: { id: projectId },
    });
    expect(h.azure.count('POST', /pushes$/)).toBe(0);
  });

  it('adds a README commit on main when asked to initialize', async () => {
    const h = makeHarness();
    const r = must(
      await h.provider.createRepo({ ...spec, initialize: true, description: 'Hello' }),
    );
    expect(r.defaultBranch).toBe('main');
    const push = h.azure.log.find((l) => l.path.endsWith('/pushes'))?.body as {
      refUpdates: { name: string; oldObjectId: string }[];
      commits: { changes: { newContent: { content: string } }[] }[];
    };
    expect(push.refUpdates[0]).toEqual({ name: 'refs/heads/main', oldObjectId: '0'.repeat(40) });
    expect(push.commits[0]?.changes[0]?.newContent.content).toBe('# fresh\n\nHello\n');
  });

  it('rolls back the new repository when the initial push fails', async () => {
    const h = makeHarness();
    h.azure.failPush = true;
    const r = await h.provider.createRepo({ ...spec, initialize: true });
    expect(code(r)).toBe('Io');
    expect(!r.ok && r.error.details['rolledBack']).toBe(true);
    expect(h.azure.repos.some((x) => x.name === 'fresh')).toBe(false);
    expect(h.azure.repos).toHaveLength(2);
  });

  it('says so when the rollback itself fails', async () => {
    const h = makeHarness();
    h.azure.failPush = true;
    h.azure.inject(
      (m) => m === 'DELETE',
      () => ({ status: 500, body: '{"message":"x"}' }),
      false,
    );
    const r = await h.provider.createRepo({ ...spec, initialize: true });
    expect(!r.ok && r.error.details['rolledBack']).toBe(false);
  });

  it('needs an organization/project owner and a valid name', async () => {
    const h = makeHarness();
    for (const owner of [undefined, 'acme', 'a/b/c']) {
      const r = await h.provider.createRepo({
        name: 'x',
        private: false,
        ...(owner === undefined ? {} : { owner }),
      });
      expect(code(r)).toBe('InvalidArgument');
    }
    expect(code(await h.provider.createRepo({ ...spec, name: 'a:b' }))).toBe('InvalidArgument');
    expect(h.http.requests).toHaveLength(0);
  });

  it('reports unknown projects and duplicate names', async () => {
    const h = makeHarness();
    expect(code(await h.provider.createRepo({ ...spec, owner: 'acme/Nope' }))).toBe('NotFound');
    expect(reason(await h.provider.createRepo({ ...spec, name: 'APP' }))).toBe('alreadyExists');
  });
});

describe('validateRepoName', () => {
  it.each(['app', 'my-repo_1', 'Ünï', 'a b', 'x'.repeat(64)])('accepts %j', (n) => {
    expect(validateRepoName(n)).toBeUndefined();
  });

  it.each([
    '',
    ' ',
    'a/b',
    'a\\b',
    'a:b',
    'a*',
    'a?',
    'a"b',
    'a<b',
    'a|b',
    'a;b',
    'a#b',
    'a$b',
    'a{b',
    'a,b',
    'a+b',
    'a=b',
    'a[b',
    '.hidden',
    'trailing.',
    ' lead',
    'trail ',
    'a\u0001b',
    'x'.repeat(65),
  ])('rejects %j', (n) => {
    expect(validateRepoName(n)?.code).toBe('InvalidArgument');
  });
});

describe('fork repository list ids', () => {
  it('uses the fork id constant consistently', () => {
    expect(forkId).not.toBe(repoId);
  });
});
