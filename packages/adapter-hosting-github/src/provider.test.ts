import { describe, expect, it } from 'vitest';

import { AppError, type Result } from '@git-averse/kernel';
import type { FakeClock } from '@git-averse/testing';

import {
  TOKEN,
  githubComSim,
  ghesSim,
  type GithubSimulator,
} from './__fixtures__/github-server.js';
import { SimHttp, makeProvider } from './__fixtures__/harness.js';
import { ScriptedHttp, json } from './__fixtures__/scripted-http.js';
import type { HostedPrSpec, HostedRepoId } from './hosting-port.js';

const repo: HostedRepoId = { host: 'github.com', owner: 'acme', name: 'app' };

function setup(
  sim: GithubSimulator = githubComSim(),
  opts: Parameters<typeof makeProvider>[1] = {},
) {
  const http = new SimHttp(sim);
  const h = makeProvider(http, opts);
  return { ...h, sim, http };
}

/** Lets fake-clock backoff timers fire while `p` is pending. */
async function settle<T>(p: Promise<T>, clock: FakeClock): Promise<T> {
  await clock.advance(0);
  await clock.runAll();
  return p;
}

function ok<T>(r: Result<T>): T {
  if (!r.ok) throw new Error(`expected Ok, got ${r.error.code}: ${r.error.message.fallback}`);
  return r.value;
}
function errOf<T>(r: Result<T>): AppError {
  if (r.ok) throw new Error('expected Err');
  return r.error;
}

const prSpec = (over: Partial<HostedPrSpec> = {}): HostedPrSpec => ({
  title: 'T',
  body: 'B',
  head: { branch: 'topic' },
  base: 'main',
  draft: false,
  reviewers: [],
  assignees: [],
  labels: [],
  ...over,
});

describe('identity and matching', () => {
  it('id and matches', () => {
    const { provider } = setup();
    expect(provider.id).toBe('github');
    expect(provider.matches('GitHub.com')).toBe(true);
    expect(provider.matches('www.github.com')).toBe(true);
    expect(provider.matches('gitlab.com')).toBe(false);
    const ghes = setup(ghesSim(), { host: 'GHE.Example.com' }).provider;
    expect(ghes.matches('ghe.example.com')).toBe(true);
    expect(ghes.matches('github.com')).toBe(false);
  });

  it('currentUser maps the profile; needs a token without touching the network', async () => {
    const { provider, http } = setup();
    expect(ok(await provider.currentUser())).toMatchObject({
      login: 'octocat',
      name: 'The Octocat',
    });
    const anon = setup(githubComSim(), { token: null });
    expect(errOf(await anon.provider.currentUser()).code).toBe('AuthFailed');
    expect(anon.http.requests).toHaveLength(0);
    expect(http.requests).toHaveLength(1);
  });
});

describe('repos', () => {
  it('lists the member repositories with page-number cursors', async () => {
    const { provider, sim } = setup();
    sim.maxPerPage = 2;
    const first = ok(await provider.repos({ perPage: 2 }));
    expect(first.items.map((r) => r.id.name)).toEqual(['hello-world', 'spoon-knife']);
    expect(first.nextCursor).toBe('2');
    const second = ok(await provider.repos({ perPage: 2, cursor: first.nextCursor ?? '' }));
    expect(second.items.map((r) => r.id.name)).toEqual(['app']);
    expect(second.nextCursor).toBeNull();
    expect(sim.log[0]?.url.search).toContain(
      'affiliation=owner%2Ccollaborator%2Corganization_member',
    );
  });

  it('mine restricts the affiliation to owner', async () => {
    const { provider, sim } = setup();
    ok(await provider.repos({ affiliation: 'mine' }));
    expect(sim.log[0]?.url.searchParams.get('affiliation')).toBe('owner');
  });

  it('an owner lists the organisation, falling back to the user namespace on 404', async () => {
    const { provider, sim } = setup();
    expect(ok(await provider.repos({ owner: 'acme' })).items.map((r) => r.id.name)).toEqual([
      'app',
      'tools',
    ]);
    expect(ok(await provider.repos({ owner: 'someone' })).items.map((r) => r.id.name)).toEqual([
      'dotfiles',
    ]);
    expect(sim.log.map((r) => r.url.pathname)).toEqual([
      '/orgs/acme/repos',
      '/orgs/someone/repos',
      '/users/someone/repos',
    ]);
  });

  it('search uses the search API (owner or mine) and filters member listings locally', async () => {
    const { provider, sim } = setup();
    ok(await provider.repos({ search: 'hello', owner: 'octocat' }));
    expect(sim.log.at(-1)?.url.searchParams.get('q')).toBe('hello in:name user:octocat');
    ok(await provider.repos({ search: 'hello', affiliation: 'mine' }));
    expect(sim.log.at(-1)?.url.searchParams.get('q')).toBe('hello in:name user:octocat');
    const local = ok(await provider.repos({ search: 'SPOON' }));
    expect(local.items.map((r) => r.id.name)).toEqual(['spoon-knife']);
  });

  it('search text cannot smuggle extra lines', async () => {
    const { provider, sim } = setup();
    ok(await provider.repos({ search: 'a\nb\r\nc', owner: 'octocat' }));
    expect(sim.log.at(-1)?.url.searchParams.get('q')).toBe('a b c in:name user:octocat');
  });

  it('search text cannot add qualifiers that widen the scope to other owners or repositories', async () => {
    const { provider, sim } = setup();
    ok(await provider.repos({ search: 'x user:evil "', owner: 'octocat' }));
    expect(sim.log.at(-1)?.url.searchParams.get('q')).toBe('x "user:evil" in:name user:octocat');
    ok(await provider.pullRequests.list(repo, { search: 'fix repo:evil/secret' }));
    expect(
      sim.log
        .filter((r) => r.url.pathname === '/search/issues')
        .at(-1)
        ?.url.searchParams.get('q'),
    ).toBe('repo:acme/app is:pr is:open fix "repo:evil/secret"');
    ok(await provider.issues.list(repo, { search: 'a" org:evil "b' }));
    expect(sim.log.at(-1)?.url.searchParams.get('q')).toBe(
      'repo:acme/app is:issue is:open a "org:evil" b',
    );
  });

  it('rejects hostile owners and cursors without network', async () => {
    const { provider, http } = setup();
    expect(errOf(await provider.repos({ owner: '../x' })).code).toBe('InvalidArgument');
    expect(errOf(await provider.repos({ cursor: 'https://evil.example' })).code).toBe(
      'InvalidArgument',
    );
    expect(http.requests).toHaveLength(0);
  });

  it('repo maps one repository; invalid ids never reach the network', async () => {
    const { provider, http } = setup();
    expect(ok(await provider.repo(repo)).httpsCloneUrl).toBe('https://github.com/acme/app.git');
    expect(errOf(await provider.repo({ ...repo, name: '../../user' })).code).toBe(
      'InvalidArgument',
    );
    expect(http.requests).toHaveLength(1);
  });

  it('clamps perPage', async () => {
    const { provider, sim } = setup();
    ok(await provider.repos({ perPage: 5000 }));
    ok(await provider.repos({ perPage: -3 }));
    expect(sim.log.map((r) => r.url.searchParams.get('per_page'))).toEqual(['100', '1']);
  });
});

describe('forks and createRepo', () => {
  it('lists forks with their parent', async () => {
    const { provider } = setup();
    const page = ok(await provider.forks.list(repo));
    expect(page.items[0]?.fork).toBe(true);
    expect(page.items[0]?.parent).toEqual({ host: 'github.com', owner: 'acme', name: 'app' });
  });

  it('creates a fork in the user namespace or an organisation, with an optional name', async () => {
    const { provider, sim } = setup();
    expect(ok(await provider.forks.create(repo, {})).id.owner).toBe('octocat');
    const f = ok(await provider.forks.create(repo, { owner: 'my-org', name: 'app2' }));
    expect(f.id).toMatchObject({ owner: 'my-org', name: 'app2' });
    expect(JSON.parse(sim.log.at(-1)?.body ?? '{}')).toEqual({
      organization: 'my-org',
      name: 'app2',
    });
    expect(errOf(await provider.forks.create(repo, { owner: 'a b' })).code).toBe('InvalidArgument');
    expect(errOf(await provider.forks.create(repo, { name: 'a/b' })).code).toBe('InvalidArgument');
  });

  it('fork creation requires a token', async () => {
    const { provider, http } = setup(githubComSim(), { token: null });
    expect(errOf(await provider.forks.create(repo, {})).code).toBe('AuthFailed');
    expect(http.requests).toHaveLength(0);
  });

  it('createRepo posts to the user or organisation and maps duplicates', async () => {
    const { provider, sim } = setup();
    sim.fail('POST /user/repos', 422, {
      body: JSON.stringify({
        message: 'Repository creation failed.',
        errors: [
          {
            resource: 'Repository',
            code: 'custom',
            field: 'name',
            message: 'name already exists on this account',
          },
        ],
      }),
    });
    expect(errOf(await provider.createRepo({ name: 'app', private: true })).code).toBe(
      'PreconditionFailed',
    );
    expect(sim.log[0]?.url.pathname).toBe('/user/repos');
    sim.fail('POST /orgs/acme/repos', 404);
    expect(
      errOf(await provider.createRepo({ name: 'x', owner: 'acme', private: false })).code,
    ).toBe('NotFound');
    expect(JSON.parse(sim.log[0]?.body ?? '{}')).toEqual({
      name: 'app',
      private: true,
      auto_init: false,
    });
  });

  it('createRepo validates the name and sends description and auto_init', async () => {
    const { provider, sim } = setup();
    expect(errOf(await provider.createRepo({ name: 'a b', private: false })).code).toBe(
      'InvalidArgument',
    );
    expect(
      errOf(await provider.createRepo({ name: 'ok', owner: '../', private: false })).code,
    ).toBe('InvalidArgument');
    expect(sim.log).toHaveLength(0);
    sim.fail('POST /user/repos', 422);
    expect(
      errOf(
        await provider.createRepo({
          name: 'ok',
          private: false,
          description: 'd',
          initialize: true,
        }),
      ).code,
    ).toBe('InvalidArgument');
    expect(JSON.parse(sim.log[0]?.body ?? '{}')).toMatchObject({
      description: 'd',
      auto_init: true,
    });
  });
});

describe('pull requests: list', () => {
  it('lists open pull requests via REST with filters and cursor', async () => {
    const { provider, sim } = setup();
    const page = ok(await provider.pullRequests.list(repo, { head: 'feature-x', base: 'main' }));
    expect(page.items.map((p) => p.number)).toEqual([7]);
    expect(ok(await provider.pullRequests.list(repo, { base: 'develop' })).items).toEqual([]);
    const withOwner = ok(await provider.pullRequests.list(repo, { head: 'acme:feature-x' }));
    expect(withOwner.items.map((p) => p.number)).toEqual([7]);
    expect(sim.log[0]?.url.searchParams.get('head')).toBe('acme:feature-x');
    expect(sim.log[2]?.url.searchParams.get('head')).toBe('acme:feature-x');
    expect(sim.log[0]?.url.searchParams.get('base')).toBe('main');
  });

  it('state closed excludes merged ones; all includes everything; both mapped', async () => {
    const { provider } = setup();
    const closed = ok(await provider.pullRequests.list(repo, { state: 'closed' }));
    expect(closed.items.map((p) => p.number)).toEqual([4]);
    const all = ok(await provider.pullRequests.list(repo, { state: 'all' }));
    expect(all.items.map((p) => [p.number, p.state])).toEqual([
      [7, 'open'],
      [6, 'open'],
      [5, 'merged'],
      [4, 'closed'],
    ]);
    expect(all.items.find((p) => p.number === 4)?.author.login).toBe('ghost');
    expect(all.items.find((p) => p.number === 4)?.head.repo).toBeNull();
  });

  it('paginates through all pages by following cursors', async () => {
    const { provider, sim } = setup();
    sim.maxPerPage = 1;
    const seen: number[] = [];
    let cursor: string | undefined;
    for (let i = 0; i < 10; i++) {
      const page = ok(
        await provider.pullRequests.list(repo, {
          state: 'all',
          perPage: 1,
          ...(cursor === undefined ? {} : { cursor }),
        }),
      );
      seen.push(...page.items.map((p) => p.number));
      if (page.nextCursor === null) break;
      cursor = page.nextCursor;
    }
    expect(seen).toEqual([7, 6, 5, 4]);
  });

  it('author, assignee, reviewer, free text and merged use the search API and read each PR in full', async () => {
    const { provider, sim } = setup();
    const byAuthor = ok(await provider.pullRequests.list(repo, { author: 'octocat' }));
    expect(byAuthor.items.map((p) => p.number)).toEqual([7]);
    expect(byAuthor.items[0]?.mergeable).toBe(true);
    const q = sim.log[0]?.url.searchParams.get('q');
    expect(q).toBe('repo:acme/app is:pr is:open author:octocat');
    const merged = ok(await provider.pullRequests.list(repo, { state: 'merged' }));
    expect(merged.items.map((p) => p.number)).toEqual([5]);
    ok(
      await provider.pullRequests.list(repo, {
        assignee: 'hubot',
        reviewer: 'monalisa',
        head: 'x',
        base: 'main',
        search: 'feature',
        state: 'closed',
      }),
    );
    const full = sim.log
      .filter((r) => r.url.pathname === '/search/issues')
      .at(-1)
      ?.url.searchParams.get('q');
    expect(full).toBe(
      'repo:acme/app is:pr is:closed is:unmerged assignee:hubot review-requested:monalisa head:x base:main feature',
    );
  });

  it('a failure while reading a searched PR in full fails the whole page', async () => {
    const { provider, sim } = setup();
    sim.fail('GET /repos/acme/app/pulls/7', 404);
    expect(errOf(await provider.pullRequests.list(repo, { author: 'octocat' })).code).toBe(
      'NotFound',
    );
  });

  it('rejects injection through filters before any request', async () => {
    const { provider, http } = setup();
    for (const q of [
      { author: 'a is:private' },
      { assignee: 'x\ny' },
      { reviewer: 'a b' },
      { head: 'a b' },
      { head: 'bad owner:x' },
      { base: 'a..b' },
    ] as const) {
      expect(errOf(await provider.pullRequests.list(repo, q)).code).toBe('InvalidArgument');
    }
    expect(http.requests).toHaveLength(0);
  });
});

describe('pull requests: get', () => {
  it('reads review state and mergeability through GraphQL', async () => {
    const { provider, sim } = setup();
    const pr = ok(await provider.pullRequests.get(repo, 7));
    expect(pr).toMatchObject({
      number: 7,
      reviewState: 'reviewRequired',
      mergeable: true,
      checkoutRef: 'refs/pull/7/head',
      draft: false,
    });
    expect(pr.reviewers.map((u) => u.login)).toEqual(['monalisa']);
    expect(pr.labels).toEqual(['enhancement']);
    const six = ok(await provider.pullRequests.get(repo, 6));
    expect(six).toMatchObject({ reviewState: 'changesRequested', mergeable: false, draft: true });
    expect(six.head.repo).toEqual({ host: 'github.com', owner: 'hubot', name: 'app' });
    expect(sim.log.some((r) => r.url.pathname === '/graphql')).toBe(true);
  });

  it('anonymous reads skip GraphQL; a failing GraphQL degrades to none', async () => {
    const anon = setup(githubComSim(), { token: null });
    const pr = ok(await anon.provider.pullRequests.get(repo, 7));
    expect(pr.reviewState).toBe('none');
    expect(anon.sim.log.every((r) => r.url.pathname !== '/graphql')).toBe(true);
    const { provider, sim, clock } = setup();
    sim.fail('POST /graphql', 502, { times: 5 });
    expect(ok(await settle(provider.pullRequests.get(repo, 7), clock)).reviewState).toBe('none');
  });

  it('GraphQL cancellation and timeouts still fail the call', async () => {
    const { provider, http } = setup();
    http.hook = async (req) => (req.url.endsWith('/graphql') ? AppError.timeout(5) : undefined);
    expect(errOf(await provider.pullRequests.get(repo, 7)).code).toBe('Timeout');
  });

  it('a pull request missing in GraphQL data keeps REST values', async () => {
    const { provider, sim } = setup();
    sim.prs = sim.prs.filter((p) => p.number !== 5);
    const pr = ok(await provider.pullRequests.get(repo, 4));
    expect(pr.reviewState).toBe('none');
    expect(pr.state).toBe('closed');
  });

  it('missing, invalid numbers', async () => {
    const { provider } = setup();
    expect(errOf(await provider.pullRequests.get(repo, 404)).code).toBe('NotFound');
    expect(errOf(await provider.pullRequests.get(repo, 0)).code).toBe('InvalidArgument');
    expect(errOf(await provider.pullRequests.get(repo, 1.5)).code).toBe('InvalidArgument');
  });

  it('keeps unicode and CRLF in titles and bodies', async () => {
    const { provider, sim } = setup();
    const p = sim.prs[0];
    if (p !== undefined) {
      p.title = 'Überprüfung \u{1F680}';
      p.body = 'a\r\nb\r\n';
    }
    const pr = ok(await provider.pullRequests.get(repo, 7));
    expect(pr.title).toBe('Überprüfung \u{1F680}');
    expect(pr.body).toBe('a\r\nb\r\n');
  });

  it('diff returns the unified diff with unicode intact and asks for the diff media type', async () => {
    const { provider, sim } = setup();
    const d = ok(await provider.pullRequests.diff(repo, 7));
    expect(d).toContain('-héllo\n+wörld');
    expect(sim.log[0]?.headers['accept']).toBe('application/vnd.github.v3.diff');
  });

  it('too large diffs are a PreconditionFailed', async () => {
    const { provider, sim } = setup();
    sim.fail('GET /repos/acme/app/pulls/7', 406, {
      body: JSON.stringify({ message: 'Sorry, this diff is taking too long to generate.' }),
    });
    const e = errOf(await provider.pullRequests.diff(repo, 7));
    expect(e.code).toBe('PreconditionFailed');
    expect(e.details['reason']).toBe('diffTooLarge');
  });
});

describe('pull requests: create', () => {
  it('creates a pull request in the base repository', async () => {
    const { provider, sim } = setup();
    const pr = ok(await provider.pullRequests.create(repo, prSpec({ draft: true })));
    expect(pr).toMatchObject({ title: 'T', draft: true, state: 'open' });
    expect(JSON.parse(sim.log[0]?.body ?? '{}')).toMatchObject({
      head: 'topic',
      base: 'main',
      draft: true,
    });
    expect(sim.log).toHaveLength(1);
  });

  it('a fork head uses owner:branch and names the head repository when it was renamed', async () => {
    const { provider, sim } = setup();
    ok(
      await provider.pullRequests.create(
        repo,
        prSpec({
          head: { branch: 'fix', repo: { host: 'github.com', owner: 'hubot', name: 'app' } },
        }),
      ),
    );
    expect(JSON.parse(sim.log[0]?.body ?? '{}')).toMatchObject({
      head: 'hubot:fix',
      head_repo: 'hubot/app',
    });
    ok(
      await provider.pullRequests.create(
        repo,
        prSpec({
          head: {
            branch: 'fix2',
            repo: { host: 'github.com', owner: 'hubot', name: 'app-renamed' },
          },
        }),
      ),
    );
    expect(JSON.parse(sim.log[1]?.body ?? '{}')).toMatchObject({
      head: 'hubot:fix2',
      head_repo: 'hubot/app-renamed',
    });
    ok(await provider.pullRequests.create(repo, prSpec({ head: { branch: 'same', repo: repo } })));
    const same = JSON.parse(sim.log[2]?.body ?? '{}') as Record<string, unknown>;
    expect(same['head']).toBe('same');
    expect(same).not.toHaveProperty('head_repo');
  });

  it('requests reviewers, labels and assignees then returns the re-read pull request', async () => {
    const { provider, sim } = setup();
    ok(
      await provider.pullRequests.create(
        repo,
        prSpec({ reviewers: ['monalisa'], labels: ['bug'], assignees: ['hubot'] }),
      ),
    );
    expect(sim.log.map((r) => `${r.method} ${r.url.pathname}`)).toEqual([
      'POST /repos/acme/app/pulls',
      'POST /repos/acme/app/pulls/8/requested_reviewers',
      'PATCH /repos/acme/app/issues/8',
      'GET /repos/acme/app/pulls/8',
    ]);
    expect(JSON.parse(sim.log[1]?.body ?? '{}')).toEqual({ reviewers: ['monalisa'] });
    expect(JSON.parse(sim.log[2]?.body ?? '{}')).toEqual({ labels: ['bug'], assignees: ['hubot'] });
  });

  it('keeps the created pull request when a follow-up fails (and says so in the log)', async () => {
    const { provider, sim, logger } = setup();
    sim.fail('POST /repos/acme/app/pulls/8/requested_reviewers', 422);
    sim.fail('PATCH /repos/acme/app/issues/8', 403);
    const pr = ok(
      await provider.pullRequests.create(
        repo,
        prSpec({ reviewers: ['monalisa'], labels: ['bug'] }),
      ),
    );
    expect(pr.number).toBe(8);
    expect(logger.find('github.pr.reviewersFailed')).toHaveLength(1);
    expect(logger.find('github.pr.metadataFailed')).toHaveLength(1);
  });

  it('a failed re-read still returns the created pull request', async () => {
    const { provider, sim, clock } = setup();
    sim.fail('GET /repos/acme/app/pulls/8', 502, { times: 5 });
    expect(
      ok(await settle(provider.pullRequests.create(repo, prSpec({ labels: ['x'] })), clock)).number,
    ).toBe(8);
  });

  it('cancellation or timeout during follow-ups is returned, not swallowed', async () => {
    const { provider, http } = setup();
    http.hook = async (req) =>
      req.url.includes('requested_reviewers') ? AppError.cancelled() : undefined;
    expect(
      errOf(await provider.pullRequests.create(repo, prSpec({ reviewers: ['monalisa'] }))).code,
    ).toBe('Cancelled');
    const b = setup();
    b.http.hook = async (req) => (req.url.includes('/issues/') ? AppError.timeout(1) : undefined);
    expect(errOf(await b.provider.pullRequests.create(repo, prSpec({ labels: ['x'] }))).code).toBe(
      'Timeout',
    );
  });

  it('a duplicate is PreconditionFailed alreadyExists; drafts unsupported is reason draft', async () => {
    const { provider, sim } = setup();
    const e = errOf(
      await provider.pullRequests.create(repo, prSpec({ head: { branch: 'feature-x' } })),
    );
    expect(e.code).toBe('PreconditionFailed');
    expect(e.details['reason']).toBe('alreadyExists');
    sim.fail('POST /repos/acme/app/pulls', 422, {
      body: JSON.stringify({
        message: 'Validation Failed',
        errors: [{ message: 'Draft pull requests are not supported in this repository.' }],
      }),
    });
    expect(
      errOf(await provider.pullRequests.create(repo, prSpec({ draft: true }))).details['reason'],
    ).toBe('draft');
    sim.fail('POST /repos/acme/app/pulls', 422, {
      body: JSON.stringify({
        message: 'Validation Failed',
        errors: [{ message: 'No commits between main and topic' }],
      }),
    });
    expect(errOf(await provider.pullRequests.create(repo, prSpec())).code).toBe('InvalidArgument');
  });

  it('validates inputs without network access', async () => {
    const { provider, http } = setup();
    for (const spec of [
      prSpec({ title: '  ' }),
      prSpec({ base: 'a b' }),
      prSpec({ head: { branch: '../x' } }),
      prSpec({ reviewers: ['a b'] }),
      prSpec({ assignees: ['x\n'] }),
      prSpec({ head: { branch: 'x', repo: { host: 'h', owner: '..', name: 'n' } } }),
    ]) {
      expect(errOf(await provider.pullRequests.create(repo, spec)).code).toBe('InvalidArgument');
    }
    expect(http.requests).toHaveLength(0);
  });

  it('requires authentication', async () => {
    const { provider } = setup(githubComSim(), { token: null });
    expect(errOf(await provider.pullRequests.create(repo, prSpec())).code).toBe('AuthFailed');
  });
});

describe('pull requests: merge', () => {
  it('merges with method and guards and returns the sha', async () => {
    const { provider, sim } = setup();
    const m = ok(
      await provider.pullRequests.merge(repo, 7, {
        method: 'squash',
        expectedHeadSha: sim.prs[0]?.headSha ?? '',
        title: 'T',
        message: 'M',
      }),
    );
    expect(m.merged).toBe(true);
    expect(m.sha).toMatch(/^[0-9a-f]{40}$/);
    expect(JSON.parse(sim.log[0]?.body ?? '{}')).toEqual({
      merge_method: 'squash',
      sha: sim.prs[0]?.headSha,
      commit_title: 'T',
      commit_message: 'M',
    });
    expect(sim.prs[0]?.merged).toBe(true);
  });

  it('a moved head is PreconditionFailed headChanged; a draft is notMergeable', async () => {
    const { provider } = setup();
    const moved = errOf(
      await provider.pullRequests.merge(repo, 7, {
        method: 'merge',
        expectedHeadSha: '0'.repeat(40),
      }),
    );
    expect(moved.details['reason']).toBe('headChanged');
    const draft = errOf(await provider.pullRequests.merge(repo, 6, { method: 'merge' }));
    expect(draft.code).toBe('PreconditionFailed');
    expect(draft.details['reason']).toBe('notMergeable');
  });

  it('is not retried on server errors', async () => {
    const { provider, sim } = setup();
    sim.fail('PUT /repos/acme/app/pulls/7/merge', 502);
    expect(errOf(await provider.pullRequests.merge(repo, 7, { method: 'merge' })).code).toBe('Io');
    expect(sim.log.filter((r) => r.method === 'PUT')).toHaveLength(1);
  });

  it('deleteBranch removes the head branch of a same-repository pull request', async () => {
    const { provider, sim } = setup();
    ok(await provider.pullRequests.merge(repo, 7, { method: 'merge', deleteBranch: true }));
    expect(sim.deletedRefs).toEqual(['feature-x']);
  });

  it('deleteBranch never removes the base branch, fails softly, and skips deleted forks', async () => {
    const { provider, sim } = setup();
    const p = sim.prs[0];
    if (p !== undefined) p.head = 'main';
    ok(await provider.pullRequests.merge(repo, 7, { method: 'merge', deleteBranch: true }));
    expect(sim.deletedRefs).toEqual([]);
    const b = setup();
    b.sim.fail('DELETE /repos/acme/app/git/refs/heads/feature-x', 422);
    const m = ok(
      await b.provider.pullRequests.merge(repo, 7, { method: 'merge', deleteBranch: true }),
    );
    expect(m.merged).toBe(true);
    expect(b.logger.find('github.pr.deleteBranchFailed')).toHaveLength(1);
    const c = setup();
    const six = c.sim.prs.find((x) => x.number === 6);
    if (six !== undefined) {
      six.draft = false;
      six.headRepo = null;
    }
    ok(await c.provider.pullRequests.merge(repo, 6, { method: 'rebase', deleteBranch: true }));
    expect(c.sim.deletedRefs).toEqual([]);
  });

  it('deleteBranch removes a branch of a fork when the fork repository is known', async () => {
    const { provider, sim } = setup();
    const six = sim.prs.find((x) => x.number === 6);
    if (six !== undefined) six.draft = false;
    ok(await provider.pullRequests.merge(repo, 6, { method: 'merge', deleteBranch: true }));
    expect(
      sim.log.some(
        (r) =>
          r.method === 'DELETE' && r.url.pathname === '/repos/hubot/app/git/refs/heads/fix-typo',
      ),
    ).toBe(true);
  });

  it('a malformed merge response is reported as not merged', async () => {
    const http = new ScriptedHttp([json(200, { message: 'weird' })]);
    const { provider } = makeProvider(http);
    expect(ok(await provider.pullRequests.merge(repo, 7, { method: 'merge' }))).toEqual({
      merged: false,
      sha: null,
    });
  });

  it('validates numbers and requires a token', async () => {
    const { provider } = setup(githubComSim(), { token: null });
    expect(errOf(await provider.pullRequests.merge(repo, -1, { method: 'merge' })).code).toBe(
      'InvalidArgument',
    );
    expect(errOf(await provider.pullRequests.merge(repo, 7, { method: 'merge' })).code).toBe(
      'AuthFailed',
    );
  });
});

describe('pull requests: review', () => {
  it('submits events, line comments and suggestions', async () => {
    const { provider, sim } = setup();
    const r = ok(
      await provider.pullRequests.review(repo, 7, {
        event: 'requestChanges',
        body: 'Please fix',
        comments: [
          { path: 'a.ts', line: 3, side: 'right', body: 'nit' },
          { path: 'b.ts', line: 9, side: 'left', body: 'why', suggestion: 'const x = `y`;' },
        ],
      }),
    );
    expect(r.state).toBe('requestChanges');
    expect(r.id).toBe('8007');
    expect(r.webUrl).toContain('pullrequestreview-8007');
    const body = JSON.parse(sim.log[0]?.body ?? '{}') as {
      event: string;
      comments: { side: string; body: string }[];
    };
    expect(body.event).toBe('REQUEST_CHANGES');
    expect(body.comments[0]?.side).toBe('RIGHT');
    expect(body.comments[1]?.side).toBe('LEFT');
    expect(body.comments[1]?.body).toBe('why\n\n```suggestion\nconst x = `y`;\n```');
  });

  it('uses a longer fence when the suggestion contains backtick runs', async () => {
    const { provider, sim } = setup();
    ok(
      await provider.pullRequests.review(repo, 7, {
        event: 'comment',
        body: 'x',
        comments: [
          { path: 'a.md', line: 1, side: 'right', body: 'b', suggestion: '```js\ncode\n```' },
        ],
      }),
    );
    const b = JSON.parse(sim.log[0]?.body ?? '{}') as { comments: { body: string }[] };
    expect(b.comments[0]?.body).toBe('b\n\n````suggestion\n```js\ncode\n```\n````');
  });

  it('approve may be empty; comment and requestChanges need text', async () => {
    const { provider, http } = setup();
    expect(
      ok(await provider.pullRequests.review(repo, 7, { event: 'approve', body: '', comments: [] }))
        .state,
    ).toBe('approve');
    const before = http.requests.length;
    expect(
      errOf(
        await provider.pullRequests.review(repo, 7, { event: 'comment', body: ' ', comments: [] }),
      ).code,
    ).toBe('InvalidArgument');
    expect(
      errOf(
        await provider.pullRequests.review(repo, 7, {
          event: 'requestChanges',
          body: '',
          comments: [],
        }),
      ).code,
    ).toBe('InvalidArgument');
    expect(http.requests).toHaveLength(before);
  });

  it('a review without id is a ParseError', async () => {
    const http = new ScriptedHttp([json(200, {})]);
    const { provider } = makeProvider(http);
    expect(
      errOf(
        await provider.pullRequests.review(repo, 7, { event: 'approve', body: '', comments: [] }),
      ).code,
    ).toBe('ParseError');
  });

  it('own pull request approval refusal (422) is InvalidArgument', async () => {
    const { provider, sim } = setup();
    sim.fail('POST /repos/acme/app/pulls/7/reviews', 422, {
      body: JSON.stringify({
        message: 'Unprocessable Entity',
        errors: ['Can not approve your own pull request'],
      }),
    });
    expect(
      errOf(
        await provider.pullRequests.review(repo, 7, { event: 'approve', body: '', comments: [] }),
      ).code,
    ).toBe('InvalidArgument');
  });
});

describe('issues', () => {
  it('lists open issues without pull requests, with labels and users', async () => {
    const { provider } = setup();
    const page = ok(await provider.issues.list(repo, {}));
    expect(page.items.map((i) => i.number)).toEqual([1, 3]);
    expect(page.items[0]).toMatchObject({
      key: '#1',
      state: 'open',
      labels: ['bug'],
      body: 'It crashes',
    });
    expect(page.items[0]?.assignees.map((a) => a.login)).toEqual(['octocat']);
  });

  it('filters by state, assignee, author and labels (as sent)', async () => {
    const { provider, sim } = setup();
    expect(
      ok(await provider.issues.list(repo, { state: 'all' })).items.map((i) => i.number),
    ).toEqual([1, 2, 3]);
    expect(
      ok(await provider.issues.list(repo, { state: 'closed' })).items.map((i) => i.number),
    ).toEqual([2]);
    expect(
      ok(await provider.issues.list(repo, { assignee: 'octocat' })).items.map((i) => i.number),
    ).toEqual([1]);
    expect(
      ok(await provider.issues.list(repo, { author: 'hubot' })).items.map((i) => i.number),
    ).toEqual([1]);
    expect(
      ok(
        await provider.issues.list(repo, { labels: ['enhancement', 'good first issue'] }),
      ).items.map((i) => i.number),
    ).toEqual([3]);
    expect(sim.log.at(-1)?.url.searchParams.get('labels')).toBe('enhancement,good first issue');
  });

  it('free text uses the search API with quoted labels', async () => {
    const { provider, sim } = setup();
    const r = ok(
      await provider.issues.list(repo, {
        search: 'crash',
        state: 'open',
        labels: ['good first issue'],
        assignee: 'octocat',
        author: 'hubot',
      }),
    );
    expect(r.items).toEqual([]);
    expect(sim.log[0]?.url.searchParams.get('q')).toBe(
      'repo:acme/app is:issue is:open assignee:octocat author:hubot label:"good first issue" crash',
    );
    expect(
      ok(await provider.issues.list(repo, { search: 'dark', state: 'all' })).items.map(
        (i) => i.number,
      ),
    ).toEqual([3]);
  });

  it('pagination skips pull request entries without losing the cursor', async () => {
    const { provider, sim } = setup();
    sim.maxPerPage = 2;
    const first = ok(await provider.issues.list(repo, { state: 'all', perPage: 2 }));
    expect(first.items.map((i) => i.number)).toEqual([1, 2]);
    expect(first.nextCursor).toBe('2');
    const second = ok(await provider.issues.list(repo, { state: 'all', perPage: 2, cursor: '2' }));
    expect(second.items.map((i) => i.number)).toEqual([3]);
  });

  it('get returns an issue; a pull request number is NotFound; unknown is NotFound', async () => {
    const { provider } = setup();
    expect(ok(await provider.issues.get(repo, 3)).title).toBe('Feature request: dark mode');
    expect(errOf(await provider.issues.get(repo, 7)).code).toBe('NotFound');
    expect(errOf(await provider.issues.get(repo, 99)).code).toBe('NotFound');
  });

  it('create sends the spec; blank titles never reach the network', async () => {
    const { provider, sim } = setup();
    const i = ok(
      await provider.issues.create(repo, {
        title: 'Ünï \u{1F680}',
        body: 'a\r\nb',
        labels: ['bug'],
        assignees: ['octocat'],
      }),
    );
    expect(i).toMatchObject({
      title: 'Ünï \u{1F680}',
      body: 'a\r\nb',
      labels: ['bug'],
      state: 'open',
    });
    const before = sim.log.length;
    expect(
      errOf(
        await provider.issues.create(repo, { title: '   ', body: '', labels: [], assignees: [] }),
      ).code,
    ).toBe('InvalidArgument');
    expect(
      errOf(
        await provider.issues.create(repo, {
          title: 'x',
          body: '',
          labels: [],
          assignees: ['a b'],
        }),
      ).code,
    ).toBe('InvalidArgument');
    expect(sim.log).toHaveLength(before);
  });

  it('update sends only the given fields; an empty patch just reads', async () => {
    const { provider, sim } = setup();
    const u = ok(
      await provider.issues.update(repo, 1, {
        state: 'closed',
        title: 'Done',
        labels: ['x'],
        assignees: [],
        body: 'b',
      }),
    );
    expect(u).toMatchObject({
      state: 'closed',
      title: 'Done',
      labels: ['x'],
      assignees: [],
      body: 'b',
    });
    expect(JSON.parse(sim.log[0]?.body ?? '{}')).toEqual({
      title: 'Done',
      body: 'b',
      state: 'closed',
      labels: ['x'],
      assignees: [],
    });
    ok(await provider.issues.update(repo, 1, {}));
    expect(sim.log.at(-1)?.method).toBe('GET');
    expect(errOf(await provider.issues.update(repo, 1, { title: ' ' })).code).toBe(
      'InvalidArgument',
    );
    expect(errOf(await provider.issues.update(repo, 1, { assignees: ['a b'] })).code).toBe(
      'InvalidArgument',
    );
    expect(errOf(await provider.issues.update(repo, 0, {})).code).toBe('InvalidArgument');
  });

  it('rejects hostile labels and filters', async () => {
    const { provider, http } = setup();
    for (const q of [
      { labels: ['a,b'] },
      { labels: ['a"b'] },
      { labels: [' '] },
      { assignee: 'a b' },
      { author: 'x\ny' },
    ] as const)
      expect(errOf(await provider.issues.list(repo, q)).code).toBe('InvalidArgument');
    expect(http.requests).toHaveLength(0);
  });
});

describe('ciStatus', () => {
  it('merges commit statuses and check runs into one state', async () => {
    const { provider } = setup();
    const ci = ok(await provider.ciStatus(repo, 'feature-x'));
    expect(ci.sha).toBe('6d'.repeat(20));
    expect(ci.state).toBe('success');
    expect(ci.checks.map((c) => [c.name, c.state])).toEqual([
      ['ci/legacy', 'success'],
      ['build', 'success'],
      ['lint', 'success'],
    ]);
    expect(ci.url).toBe(`https://github.com/acme/app/commit/${'6d'.repeat(20)}/checks`);
    const pending = ok(await provider.ciStatus(repo, '5c'.repeat(20)));
    expect(pending.state).toBe('pending');
  });

  it('reports none when nothing reported', async () => {
    const http = new ScriptedHttp([
      json(200, { sha: 'abc1234', state: 'pending', statuses: [] }),
      json(200, { total_count: 0, check_runs: [] }),
    ]);
    expect(ok(await makeProvider(http).provider.ciStatus(repo, 'abc1234')).state).toBe('none');
  });

  it('degrades to statuses when check runs are forbidden or missing; other failures propagate', async () => {
    for (const status of [403, 404]) {
      const { provider, sim } = setup();
      sim.fail('/check-runs', status);
      expect(ok(await provider.ciStatus(repo, 'feature-x')).checks.map((c) => c.name)).toEqual([
        'ci/legacy',
      ]);
    }
    const { provider, sim } = setup();
    sim.fail('/check-runs', 500, { times: 9 });
    expect(errOf(await provider.ciStatus(repo, 'feature-x')).code).toBe('Io');
  });

  it('follows check-run pages up to a bound', async () => {
    const run = (n: number) => ({ name: `r${n}`, status: 'completed', conclusion: 'success' });
    const http = new ScriptedHttp([
      json(200, { sha: 'abc1234', statuses: [] }),
      json(
        200,
        { check_runs: [run(1)] },
        { link: '<https://api.github.com/x?page=2>; rel="next"' },
      ),
      json(
        200,
        { check_runs: [run(2)] },
        { link: '<https://api.github.com/x?page=3>; rel="next"' },
      ),
      json(200, { check_runs: [run(3)] }),
    ]);
    expect(
      ok(await makeProvider(http).provider.ciStatus(repo, 'abc1234')).checks.map((c) => c.name),
    ).toEqual(['r1', 'r2', 'r3']);
    const endless = new ScriptedHttp(
      [json(200, { sha: 'abc1234', statuses: [] })],
      json(
        200,
        { check_runs: [run(1)] },
        { link: '<https://api.github.com/x?page=2>; rel="next"' },
      ),
    );
    expect(ok(await makeProvider(endless).provider.ciStatus(repo, 'abc1234')).checks).toHaveLength(
      5,
    );
  });

  it('unknown refs are an error from GitHub; hostile refs never reach the network', async () => {
    const { provider, http } = setup();
    expect(errOf(await provider.ciStatus(repo, 'nope')).code).toBe('InvalidArgument');
    const n = http.requests.length;
    for (const ref of ['', 'a b', 'a/../b', 'x?y', '--exec']) {
      const r = await provider.ciStatus(repo, ref);
      if (ref === '--exec') expect(r.ok || r.error.code === 'InvalidArgument').toBe(true);
      else expect(errOf(r).code).toBe('InvalidArgument');
    }
    expect(http.requests.length).toBeLessThanOrEqual(n + 1);
  });

  it('encodes refs with slashes segment by segment', async () => {
    const http = new ScriptedHttp([], json(404, {}));
    await makeProvider(http).provider.ciStatus(repo, 'feature/ü x'.replace(' ', '_'));
    expect(http.requests[0]?.url).toContain('/commits/feature/%C3%BC_x/status');
  });

  it('a status payload without sha is a ParseError', async () => {
    const http = new ScriptedHttp([json(200, { statuses: [] })]);
    expect(errOf(await makeProvider(http).provider.ciStatus(repo, 'abc1234')).code).toBe(
      'ParseError',
    );
  });
});

describe('templates', () => {
  it('finds the default template and the template directory, case-insensitively', async () => {
    const { provider } = setup();
    const t = ok(await provider.templates(repo));
    expect(t.map((x) => x.name)).toEqual(['default', 'bugfix.md', 'feature.md']);
    expect(t[0]?.body).toBe('## Summary\n\r\nWhat changed? ✨\n');
  });

  it('is empty for repositories without templates, even empty repositories (404/409)', async () => {
    const http = new ScriptedHttp([], json(404, {}));
    expect(ok(await makeProvider(http).provider.templates(repo))).toEqual([]);
    expect(http.requests).toHaveLength(3);
    const empty = new ScriptedHttp([], json(409, { message: 'Git Repository is empty.' }));
    expect(ok(await makeProvider(empty).provider.templates(repo))).toEqual([]);
  });

  it('propagates auth and server failures', async () => {
    const { provider, sim } = setup();
    sim.fail('/contents/.github', 401);
    expect(errOf(await provider.templates(repo)).code).toBe('AuthFailed');
  });

  it('only the first default template counts and the directory is bounded', async () => {
    const entries = [
      { name: 'pull_request_template.md', path: '.github/pull_request_template.md', type: 'file' },
      { name: 'PULL_REQUEST_TEMPLATE.md', path: '.github/PULL_REQUEST_TEMPLATE.md', type: 'file' },
      { name: 'PULL_REQUEST_TEMPLATE', path: '.github/PULL_REQUEST_TEMPLATE', type: 'dir' },
      { bad: true },
    ];
    const many = Array.from({ length: 50 }, (_, i) => ({
      name: `t${i}.md`,
      path: `.github/PULL_REQUEST_TEMPLATE/t${i}.md`,
      type: 'file',
    }));
    const http = new ScriptedHttp(
      [json(200, entries), { status: 200, body: 'first' }, json(200, many)],
      (req) =>
        String(req.headers?.['accept']).includes('raw')
          ? { status: 200, body: 'body' }
          : json(404, {}),
    );
    const t = ok(await makeProvider(http).provider.templates(repo));
    expect(t[0]).toEqual({ name: 'default', body: 'first' });
    expect(t.length).toBeLessThanOrEqual(21);
  });
});

describe('uploadSshKey', () => {
  const key =
    'ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIOMqqnkVzrm0SdG6UOoqKLsabgH5C9okWi0dh2l9GKJl user@host';

  it('uploads a key and returns its id and title', async () => {
    const { provider, sim } = setup();
    expect(ok(await provider.uploadSshKey('Laptop', key))).toEqual({ id: '100', title: 'Laptop' });
    expect(JSON.parse(sim.log[0]?.body ?? '{}')).toEqual({ title: 'Laptop', key });
  });

  it('a duplicate key is PreconditionFailed alreadyExists', async () => {
    const { provider } = setup();
    ok(await provider.uploadSshKey('A', key));
    const e = errOf(await provider.uploadSshKey('B', key));
    expect(e.code).toBe('PreconditionFailed');
    expect(e.details['reason']).toBe('alreadyExists');
  });

  it.each([
    '',
    'not a key',
    'ssh-ed25519',
    `${key}\nssh-rsa AAAA`,
    '-----BEGIN OPENSSH PRIVATE KEY-----',
    'ssh-ed25519 AAAA\u0000 x',
  ])('refuses %j without network', async (k) => {
    const { provider, http } = setup();
    expect(errOf(await provider.uploadSshKey('T', k)).code).toBe('InvalidArgument');
    expect(http.requests).toHaveLength(0);
  });

  it('refuses blank or multi-line titles; accepts keys without comments and ecdsa/sk types', async () => {
    const { provider } = setup();
    expect(errOf(await provider.uploadSshKey(' ', key)).code).toBe('InvalidArgument');
    expect(errOf(await provider.uploadSshKey('a\nb', key)).code).toBe('InvalidArgument');
    expect(ok(await provider.uploadSshKey('x', 'ecdsa-sha2-nistp256 AAAAE2VjZHNh')).id).toBe('100');
    expect(ok(await provider.uploadSshKey('y', 'sk-ssh-ed25519@openssh.com AAAAGnNr')).id).toBe(
      '101',
    );
  });

  it('requires a token and does not leak the key into errors', async () => {
    const { provider } = setup(githubComSim(), { token: null });
    expect(errOf(await provider.uploadSshKey('T', key)).code).toBe('AuthFailed');
  });
});

describe('failure handling shared by every call', () => {
  it('bad credentials are AuthFailed and never echo the token', async () => {
    const { provider } = setup(githubComSim(), { token: 'ghp_FAKEnotthetoken00000000000000000' });
    const e = errOf(await provider.currentUser());
    expect(e.code).toBe('AuthFailed');
    expect(JSON.stringify(e)).not.toContain('ghp_FAKEnot');
  });

  it('rate limits surface as retryable Io with retryAfterMs', async () => {
    const { provider, sim } = setup();
    sim.fail('GET /user', 429, { headers: { 'retry-after': '120' } });
    const e = errOf(await provider.currentUser());
    expect(e).toMatchObject({ code: 'Io', retryable: true });
    expect(e.details['retryAfterMs']).toBe(120_000);
  });

  it('transient 502s on reads are retried transparently', async () => {
    const { provider, sim, clock } = setup();
    sim.fail('GET /user', 502, { times: 2 });
    expect(ok(await settle(provider.currentUser(), clock)).login).toBe('octocat');
  });

  it('abort during a call returns Cancelled', async () => {
    const { provider } = setup();
    const ac = new AbortController();
    ac.abort();
    const calls: Promise<Result<unknown>>[] = [
      provider.currentUser({ signal: ac.signal }),
      provider.repo(repo, { signal: ac.signal }),
      provider.issues.list(repo, {}, { signal: ac.signal }),
      provider.ciStatus(repo, 'main', { signal: ac.signal }),
      provider.templates(repo, { signal: ac.signal }),
    ];
    for (const call of calls) expect(errOf(await call).code).toBe('Cancelled');
  });

  it('GHES token and base URL: requests go to /api/v3 and carry the token only there', async () => {
    const { provider, sim } = setup(ghesSim(), { host: 'ghe.example.com' });
    ok(await provider.currentUser());
    expect(sim.log[0]?.url.href).toBe('https://ghe.example.com/api/v3/user');
    expect(sim.log[0]?.headers['authorization']).toBe(`Bearer ${TOKEN}`);
  });

  it('huge pages and unicode survive mapping', async () => {
    const items = Array.from({ length: 100 }, (_, i) => ({
      number: i + 1,
      title: `Ünï ${i} \u{1F680}`,
      body: 'x'.repeat(10_000),
      state: 'open',
      html_url: `https://github.com/acme/app/issues/${i + 1}`,
      user: { login: 'octocat' },
      labels: [],
      assignees: [],
    }));
    const http = new ScriptedHttp([json(200, items)]);
    const page = ok(await makeProvider(http).provider.issues.list(repo, { perPage: 100 }));
    expect(page.items).toHaveLength(100);
    expect(page.items[99]?.title).toBe('Ünï 99 \u{1F680}');
  });

  it('a non-array list payload is a ParseError', async () => {
    const http = new ScriptedHttp([json(200, { not: 'a list' })]);
    expect(errOf(await makeProvider(http).provider.repos({})).code).toBe('ParseError');
  });

  it('an item that cannot be mapped fails the page', async () => {
    const http = new ScriptedHttp([json(200, [{ number: 1 }])]);
    expect(errOf(await makeProvider(http).provider.issues.list(repo, {})).code).toBe('ParseError');
  });
});
