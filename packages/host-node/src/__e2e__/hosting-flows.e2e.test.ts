/**
 * End-to-end (Round 2, 0.5): hosting through `createCore` with the real GitHub and GitLab
 * adapters, over both transports. The network is an undici `MockAgent` with net connect disabled
 * (`hosting-sim.ts`): recorded-shape payloads, pagination headers and scripted rate limits. The
 * repositories' remotes name github.com and gitlab.com; nothing is fetched from them.
 *
 * Flows per provider: connect an account with a (fake) token, match the hosted remote, list pull
 * requests page by page, list issues, create a pull request, wait out a short rate limit and
 * surface a long one as a retryable error. Tokens never reach events, logs or results.
 */
import { readdir, readFile } from 'node:fs/promises';
import { join } from 'node:path';

import { afterAll, afterEach, beforeAll, describe, expect, it } from 'vitest';

import {
  RepoFixture,
  makeIsolatedGitEnv,
  type IsolatedGitEnv,
  type Repo,
} from '@git-averse/git-fixtures';

import {
  bootFeatureCore,
  codeOf,
  ok,
  transportKinds,
  type FeatureCore,
  type TransportKind,
} from '../__fixtures__/features.js';
import {
  githubToken,
  gitlabToken,
  mockHostingNetwork,
  type HostingNetwork,
} from '../__fixtures__/hosting-sim.js';

let iso: IsolatedGitEnv;
const cleanup: (() => Promise<void>)[] = [];

beforeAll(async () => {
  iso = await makeIsolatedGitEnv();
});
afterEach(async () => {
  for (const fn of cleanup.splice(0).reverse()) await fn();
});
afterAll(async () => {
  await iso.dispose();
});

interface Setup {
  readonly f: FeatureCore;
  readonly net: HostingNetwork;
  readonly repo: Repo;
  readonly repoId: string;
}

/** A repository whose `origin` is `url`, a core whose HTTP is the mocked network. */
async function setup(kind: TransportKind, url: string): Promise<Setup> {
  const net = mockHostingNetwork();
  cleanup.push(() => net.dispose());
  const repo = await RepoFixture.in(iso)
    .commit('a', { files: { 'a.txt': 'a\n' } })
    .branch('feature/x', { checkout: true })
    .commit('x', { files: { 'x.txt': 'x\n' } })
    .checkout('main')
    .build();
  cleanup.push(() => repo.dispose());
  await repo.git(['remote', 'add', 'origin', url]);
  const f = await bootFeatureCore(iso, kind, {
    events: ['account.connected', 'circuit.opened'],
    extra: { overrides: { http: net.http } },
  });
  cleanup.push(() => f.dispose());
  return { f, net, repo, repoId: await f.open(repo.path) };
}

/** No file of the isolated HOME or the app data holds `token`; nor do events or logs. */
async function expectTokenNowhere(s: Setup, token: string): Promise<void> {
  for (const dir of [iso.home, s.f.appDataDir]) {
    for (const e of await readdir(dir, { withFileTypes: true, recursive: true })) {
      if (!e.isFile()) continue;
      const file = join(e.parentPath, e.name);
      expect((await readFile(file, 'latin1')).includes(token), file).toBe(false);
    }
  }
  expect(JSON.stringify(s.f.events)).not.toContain(token);
  expect(JSON.stringify(s.f.sink.records)).not.toContain(token);
}

describe.each(transportKinds)('GitHub through createCore over %s', (kind) => {
  it('connects, lists pull requests page by page and issues, creates a pull request', async () => {
    const s = await setup(kind, 'https://github.com/acme/app.git');
    const { client } = s.f;

    const providers = ok(await client.call('hosting.provider.list', {})).providers;
    expect(providers.map((p) => p.id).sort()).toEqual(
      ['azure', 'bitbucketCloud', 'bitbucketDc', 'gitea', 'github', 'gitlab'].sort(),
    );

    const account = ok(
      await client.call('hosting.account.connect', { providerId: 'github', token: githubToken }),
    ).account;
    expect(account).toMatchObject({ providerId: 'github', host: 'github.com', login: 'ann' });
    // The token lives in the (isolated, in-memory) credential store, never in the documents.
    expect(s.f.credentials.size).toBe(1);

    const remotes = ok(await client.call('hosting.remote.list', { repoId: s.repoId })).remotes;
    expect(remotes[0]).toMatchObject({ remote: 'origin', providerId: 'github' });
    expect(remotes[0]?.repo).toMatchObject({ host: 'github.com', owner: 'acme', name: 'app' });

    // Pagination: 5 open pull requests, 2 per page.
    const seen: number[] = [];
    let cursor: string | undefined;
    let pages = 0;
    do {
      const page = ok(
        await client.call('hosting.pull.list', {
          repoId: s.repoId,
          perPage: 2,
          ...(cursor === undefined ? {} : { cursor }),
        }),
      );
      seen.push(...page.items.map((p) => p.number));
      cursor = page.nextCursor ?? undefined;
      pages++;
    } while (cursor !== undefined && pages < 10);
    expect(seen).toEqual([15, 14, 13, 12, 11]);
    expect(pages).toBe(3);

    // Issues: the pull request the issues endpoint also returns is filtered out.
    const issues = ok(await client.call('hosting.issue.list', { repoId: s.repoId })).items;
    expect(issues.map((i) => i.number)).toEqual([7, 6]);

    // Create a pull request from the local branch.
    const created = ok(
      await client.call('hosting.pull.create', {
        repoId: s.repoId,
        title: 'Add x',
        body: 'Adds x.txt',
        branch: 'feature/x',
        base: 'main',
      }),
    ).pullRequest;
    expect(created).toMatchObject({
      title: 'Add x',
      head: { ref: 'feature/x' },
      base: { ref: 'main' },
    });
    const post = s.net.github.requests.filter((r) => r.method === 'POST');
    expect(post).toEqual([{ method: 'POST', path: '/repos/acme/app/pulls', authorized: true }]);
    expect(s.net.github.requests.every((r) => r.authorized)).toBe(true);

    await expectTokenNowhere(s, githubToken);
  });

  it('waits out a short rate limit; a long one is a retryable Io error with the wait', async () => {
    const s = await setup(kind, 'https://github.com/acme/app.git');
    const { client } = s.f;
    ok(await client.call('hosting.account.connect', { providerId: 'github', token: githubToken }));
    const isList = (r: { method: string; url: URL }): boolean =>
      r.method === 'GET' && r.url.pathname === '/repos/acme/app/pulls';

    s.net.github.failNext(isList, {
      status: 429,
      headers: { 'retry-after': '1', 'content-type': 'application/json' },
      body: { message: 'API rate limit exceeded' },
    });
    const started = Date.now();
    const page = ok(await client.call('hosting.pull.list', { repoId: s.repoId }));
    expect(page.items).toHaveLength(5);
    expect(Date.now() - started).toBeGreaterThanOrEqual(900);
    expect(
      s.net.github.requests.filter((r) => r.path.startsWith('/repos/acme/app/pulls')),
    ).toHaveLength(2);

    s.net.github.failNext(isList, {
      status: 403,
      headers: {
        'x-ratelimit-remaining': '0',
        'retry-after': '3600',
        'content-type': 'application/json',
      },
      body: { message: 'API rate limit exceeded for user' },
    });
    const limited = await client.call('hosting.pull.list', { repoId: s.repoId });
    expect(codeOf(limited)).toBe('Io');
    expect(limited).toMatchObject({
      error: { retryable: true, details: { reason: 'rateLimited', retryAfterMs: 3_600_000 } },
    });
  });

  it('a refused token is AuthFailed and stores nothing', async () => {
    const s = await setup(kind, 'https://github.com/acme/app.git');
    const res = await s.f.client.call('hosting.account.connect', {
      providerId: 'github',
      token: 'ghp_FAKEwrongTOKENfakeWRONGtoken009',
    });
    expect(codeOf(res)).toBe('AuthFailed');
    expect(JSON.stringify(res)).not.toContain('ghp_FAKEwrongTOKENfakeWRONGtoken009');
    expect(ok(await s.f.client.call('hosting.account.list', {})).accounts).toEqual([]);
    expect(s.f.credentials.size).toBe(0);
  });
});

describe.each(transportKinds)('GitLab through createCore over %s', (kind) => {
  it('connects, pages merge requests by x-next-page, lists issues, creates one, rides out a 429', async () => {
    const s = await setup(kind, 'https://gitlab.com/acme/app.git');
    const { client } = s.f;
    const account = ok(
      await client.call('hosting.account.connect', { providerId: 'gitlab', token: gitlabToken }),
    ).account;
    expect(account).toMatchObject({ providerId: 'gitlab', host: 'gitlab.com', login: 'ann' });

    const first = ok(await client.call('hosting.pull.list', { repoId: s.repoId, perPage: 3 }));
    expect(first.items.map((p) => p.number)).toEqual([5, 4, 3]);
    expect(first.nextCursor).not.toBeNull();
    const second = ok(
      await client.call('hosting.pull.list', {
        repoId: s.repoId,
        perPage: 3,
        cursor: first.nextCursor ?? '',
      }),
    );
    expect(second.items.map((p) => p.number)).toEqual([2, 1]);
    expect(second.nextCursor).toBeNull();

    const issues = ok(await client.call('hosting.issue.list', { repoId: s.repoId })).items;
    expect(issues.map((i) => i.number)).toEqual([3]);

    s.net.gitlab.failNext((r) => r.method === 'POST', {
      status: 429,
      headers: { 'retry-after': '1', 'content-type': 'application/json' },
      body: { message: 'Retry later' },
    });
    // A 429 means the request was not processed, so even the POST is retried after the wait.
    const started = Date.now();
    const created = ok(
      await client.call('hosting.pull.create', {
        repoId: s.repoId,
        title: 'Add x',
        body: 'Adds x.txt',
        branch: 'feature/x',
        base: 'main',
      }),
    ).pullRequest;
    expect(Date.now() - started).toBeGreaterThanOrEqual(900);
    expect(created).toMatchObject({ number: 6, title: 'Add x', head: { ref: 'feature/x' } });
    expect(s.net.gitlab.requests.filter((r) => r.method === 'POST')).toHaveLength(2);
    expect(s.net.gitlab.mrs).toHaveLength(6);
    await expectTokenNowhere(s, gitlabToken);
  });
});
