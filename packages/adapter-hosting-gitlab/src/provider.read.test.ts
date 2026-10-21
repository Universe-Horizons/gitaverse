import { describe, expect, it } from 'vitest';

import {
  code,
  error,
  harness,
  json,
  projectApi,
  repoId,
  value,
  type Harness,
} from './__fixtures__/harness.js';
import { obj, payload, payloadText } from './__fixtures__/load.js';

const sha = 'b3f0c2a9d4e5f60718293a4b5c6d7e8f90a1b2c3';

function withMr(h: Harness): void {
  h.route('GET', `${projectApi}/merge_requests/7`, json(200, payloadText('mr-open')));
  h.route(
    'GET',
    `${projectApi}/merge_requests/7/approvals`,
    json(200, { approved_by: [], approvals_left: 1 }),
  );
}

describe('currentUser and repositories', () => {
  it('maps the user', async () => {
    const h = harness();
    h.route('GET', 'user', json(200, payloadText('user')));
    expect(value(await h.provider.currentUser()).login).toBe('ann');
    h.route('GET', 'user', json(200, { nope: 1 }));
    expect(code(await h.provider.currentUser())).toBe('ParseError');
    h.route('GET', 'user', json(401, { message: '401 Unauthorized' }));
    expect(code(await h.provider.currentUser())).toBe('AuthFailed');
  });

  it('repo maps a nested-group project and errors', async () => {
    const h = harness();
    h.route('GET', projectApi, json(200, payloadText('project')));
    const r = value(await h.provider.repo(repoId));
    expect(r.id).toEqual(repoId);
    expect(h.http.requests[0]?.url).toBe(
      'https://gitlab.com/api/v4/projects/acme%2Fplatform%2Fapp',
    );
    h.route('GET', projectApi, json(404, { message: '404 Project Not Found' }));
    expect(code(await h.provider.repo(repoId))).toBe('NotFound');
    h.route('GET', projectApi, json(200, []));
    expect(code(await h.provider.repo(repoId))).toBe('ParseError');
    expect(code(await h.provider.repo({ ...repoId, name: '..' }))).toBe('InvalidArgument');
  });

  it('repos lists owned (mine) and member projects with paging', async () => {
    const h = harness();
    h.route('GET', 'projects', json(200, [payload('project')], { 'x-next-page': '2' }));
    const mine = value(
      await h.provider.repos({ affiliation: 'mine', perPage: 50, search: 'ap p' }),
    );
    expect(mine.items).toHaveLength(1);
    expect(mine.nextCursor).toBe('p2');
    const url = new URL(h.http.requests[0]?.url ?? '');
    expect(url.searchParams.get('owned')).toBe('true');
    expect(url.searchParams.get('per_page')).toBe('50');
    expect(url.searchParams.get('search')).toBe('ap p');
    await h.provider.repos({ affiliation: 'member', cursor: 'p2' });
    const member = new URL(h.http.requests[1]?.url ?? '');
    expect(member.searchParams.get('membership')).toBe('true');
    expect(member.searchParams.get('page')).toBe('2');
    expect(member.searchParams.has('owned')).toBe(false);
  });

  it('repos for an owner uses the group, then falls back to the user', async () => {
    const h = harness();
    h.route('GET', 'groups/acme%2Fplatform/projects', json(200, [payload('project')]));
    const r = value(await h.provider.repos({ owner: 'acme/platform' }));
    expect(r.nextCursor).toBeNull();
    expect(new URL(h.http.requests[0]?.url ?? '').searchParams.get('include_subgroups')).toBe(
      'true',
    );

    const u = harness();
    u.route('GET', 'groups/ann/projects', json(404, {}));
    u.route('GET', 'users/ann/projects', json(200, [payload('project-fork')]));
    expect(value(await u.provider.repos({ owner: 'ann' })).items[0]?.fork).toBe(true);
    expect(u.seen().map((s) => s.split('?')[0])).toEqual([
      'GET groups/ann/projects',
      'GET users/ann/projects',
    ]);

    const f = harness();
    f.route('GET', 'groups/ann/projects', json(500, {}));
    expect(code(await f.provider.repos({ owner: 'ann' }))).toBe('Io');
    expect(code(await f.provider.repos({ owner: '../x' }))).toBe('InvalidArgument');
  });

  it('repos rejects a foreign cursor and a malformed list', async () => {
    const h = harness();
    expect(code(await h.provider.repos({ cursor: 'zzz' }))).toBe('InvalidArgument');
    h.route('GET', 'projects', json(200, { not: 'a list' }));
    expect(code(await h.provider.repos({}))).toBe('ParseError');
    expect(h.http.requests).toHaveLength(1);
  });

  it('forks.list pages through forks', async () => {
    const h = harness();
    h.route('GET', `${projectApi}/forks`, json(200, [payload('project-fork')]));
    const page = value(await h.provider.forks.list(repoId, { perPage: 5 }));
    expect(page.items[0]?.parent).toEqual(repoId);
    expect(code(await h.provider.forks.list(repoId, { cursor: 'x' }))).toBe('InvalidArgument');
    expect(code(await h.provider.forks.list({ ...repoId, owner: '' }))).toBe('InvalidArgument');
  });
});

describe('merge requests', () => {
  it('list maps merge requests, resolves fork sources once and passes filters', async () => {
    const h = harness();
    h.route(
      'GET',
      `${projectApi}/merge_requests`,
      json(
        200,
        [payload('mr-open'), payload('mr-fork-draft'), { ...obj('mr-fork-draft'), iid: 9 }],
        {
          'x-next-page': '3',
        },
      ),
    );
    h.route('GET', 'projects/77', json(200, payloadText('project-fork')));
    const page = value(
      await h.provider.pullRequests.list(repoId, {
        state: 'all',
        author: 'ann',
        assignee: 'bob',
        reviewer: 'cy',
        head: 'bob:typo',
        base: 'main',
        search: 'fix',
        perPage: 10,
        cursor: 'p2',
      }),
    );
    expect(page.items.map((p) => p.number)).toEqual([7, 8, 9]);
    expect(page.nextCursor).toBe('p3');
    expect(page.items[1]?.head.repo?.owner).toBe('bob');
    expect(h.seen().filter((s) => s.startsWith('GET projects/77'))).toHaveLength(1);
    const q = new URL(h.http.requests[0]?.url ?? '').searchParams;
    expect(Object.fromEntries(q)).toMatchObject({
      state: 'all',
      author_username: 'ann',
      assignee_username: 'bob',
      reviewer_username: 'cy',
      source_branch: 'typo',
      target_branch: 'main',
      search: 'fix',
      per_page: '10',
      page: '2',
    });
  });

  it('list defaults to open merge requests and maps state filters', async () => {
    const h = harness();
    h.route('GET', `${projectApi}/merge_requests`, json(200, []));
    value(await h.provider.pullRequests.list(repoId, {}));
    value(await h.provider.pullRequests.list(repoId, { state: 'closed' }));
    value(await h.provider.pullRequests.list(repoId, { state: 'merged', head: 'plain' }));
    const states = h.http.requests.map((r) => new URL(r.url).searchParams.get('state'));
    expect(states).toEqual(['opened', 'closed', 'merged']);
    expect(new URL(h.http.requests[2]?.url ?? '').searchParams.get('source_branch')).toBe('plain');
  });

  it('a deleted or private fork leaves head.repo null; other failures propagate', async () => {
    const h = harness();
    h.route('GET', `${projectApi}/merge_requests`, json(200, [payload('mr-fork-draft')]));
    h.route('GET', 'projects/77', json(404, {}));
    const pr = value(await h.provider.pullRequests.list(repoId, {})).items[0];
    expect(pr?.head.repo).toBeNull();
    await h.clock.advance(6 * 60_000); // the negative answer is cached for five minutes
    h.route('GET', 'projects/77', json(500, {}));
    expect(code(await h.provider.pullRequests.list(repoId, {}))).toBe('Io');
  });

  it('caches fork lookups and caps the number of lookups per page', async () => {
    const h = harness();
    h.route('GET', `${projectApi}/merge_requests`, json(200, [payload('mr-fork-draft')]));
    h.route('GET', 'projects/77', json(200, payloadText('project-fork')));
    value(await h.provider.pullRequests.list(repoId, {}));
    value(await h.provider.pullRequests.list(repoId, {}));
    expect(h.seen().filter((s) => s === 'GET projects/77')).toHaveLength(1);
    await h.clock.advance(6 * 60_000);
    value(await h.provider.pullRequests.list(repoId, {}));
    expect(h.seen().filter((s) => s === 'GET projects/77')).toHaveLength(2);

    const many = harness();
    const mrs = Array.from({ length: 25 }, (_, i) => ({
      ...obj('mr-fork-draft'),
      iid: i + 1,
      source_project_id: 1000 + i,
    }));
    many.route('GET', `${projectApi}/merge_requests`, json(200, mrs));
    many.http.route(/\/projects\/\d+$/, json(404, {}));
    const items = value(await many.provider.pullRequests.list(repoId, {})).items;
    expect(items).toHaveLength(25);
    expect(many.seen().filter((s) => /^GET projects\/\d+$/.test(s))).toHaveLength(20);
  });

  it('list reports a malformed page', async () => {
    const h = harness();
    h.route('GET', `${projectApi}/merge_requests`, json(200, { x: 1 }));
    expect(code(await h.provider.pullRequests.list(repoId, {}))).toBe('ParseError');
    h.route('GET', `${projectApi}/merge_requests`, json(200, [{ iid: 1 }]));
    expect(code(await h.provider.pullRequests.list(repoId, {}))).toBe('ParseError');
    expect(code(await h.provider.pullRequests.list(repoId, { cursor: 'bad' }))).toBe(
      'InvalidArgument',
    );
  });

  it('get adds the review state from approvals', async () => {
    const h = harness();
    withMr(h);
    const pr = value(await h.provider.pullRequests.get(repoId, 7));
    expect(pr.reviewState).toBe('reviewRequired');
    h.route(
      'GET',
      `${projectApi}/merge_requests/7/approvals`,
      json(200, { approved_by: [{ user: {} }], approvals_left: 0 }),
    );
    expect(value(await h.provider.pullRequests.get(repoId, 7)).reviewState).toBe('approved');
  });

  it('get survives a failing approvals endpoint but not cancellation or a missing merge request', async () => {
    const h = harness();
    h.route('GET', `${projectApi}/merge_requests/7`, json(200, payloadText('mr-open')));
    h.route('GET', `${projectApi}/merge_requests/7/approvals`, json(403, {}));
    expect(value(await h.provider.pullRequests.get(repoId, 7)).reviewState).toBe('reviewRequired');
    h.route('GET', `${projectApi}/merge_requests/7/approvals`, { error: 'Timeout' });
    expect(code(await h.provider.pullRequests.get(repoId, 7))).toBe('Timeout');
    h.route('GET', `${projectApi}/merge_requests/404`, json(404, {}));
    expect(code(await h.provider.pullRequests.get(repoId, 404))).toBe('NotFound');
    expect(code(await h.provider.pullRequests.get(repoId, 0))).toBe('InvalidArgument');
    expect(code(await h.provider.pullRequests.get(repoId, 1.5))).toBe('InvalidArgument');
    h.route('GET', `${projectApi}/merge_requests/5`, json(200, []));
    expect(code(await h.provider.pullRequests.get(repoId, 5))).toBe('ParseError');
  });

  it('get resolves a fork head', async () => {
    const h = harness();
    h.route('GET', `${projectApi}/merge_requests/8`, json(200, payloadText('mr-fork-draft')));
    h.route('GET', `${projectApi}/merge_requests/8/approvals`, json(200, {}));
    h.route('GET', 'projects/77', json(200, payloadText('project-fork')));
    const pr = value(await h.provider.pullRequests.get(repoId, 8));
    expect(pr.head.cloneUrl).toBe('https://gitlab.com/bob/app.git');
    expect(pr.draft).toBe(true);
  });

  it('clone URLs of same-repository sides follow the self-managed base URL', async () => {
    const h = harness({ host: 'git.corp', baseUrl: 'https://git.corp/gitlab' });
    withMr(h);
    const pr = value(
      await h.provider.pullRequests.get(
        { host: 'git.corp', owner: 'acme/platform', name: 'app' },
        7,
      ),
    );
    expect(pr.base.cloneUrl).toBe('https://git.corp/gitlab/acme/platform/app.git');
  });
});

describe('state filters', () => {
  it('refuses states outside the port (no prototype lookups), without a request', async () => {
    const h = harness();
    const bad = 'toString' as unknown as 'open';
    expect(code(await h.provider.pullRequests.list(repoId, { state: bad }))).toBe(
      'InvalidArgument',
    );
    expect(code(await h.provider.issues.list(repoId, { state: bad }))).toBe('InvalidArgument');
    expect(h.http.requests).toHaveLength(0);
  });
});

describe('diff', () => {
  const diffPath = `${projectApi}/merge_requests/7`;
  it('returns the raw diff', async () => {
    const h = harness();
    h.route('GET', `${diffPath}/raw_diffs`, { status: 200, body: 'diff --git a/x b/x\n+ü\r\n' });
    expect(value(await h.provider.pullRequests.diff(repoId, 7))).toBe('diff --git a/x b/x\n+ü\r\n');
    expect(h.http.requests[0]?.headers?.['accept']).toContain('text/plain');
    expect(h.http.requests[0]?.maxResponseBytes).toBeGreaterThan(16 * 1024 * 1024);
  });

  it('falls back to /changes on servers without raw_diffs', async () => {
    const h = harness();
    h.route('GET', `${diffPath}/raw_diffs`, json(404, {}));
    h.route('GET', `${diffPath}/changes`, json(200, payloadText('changes')));
    const text = value(await h.provider.pullRequests.diff(repoId, 7));
    expect(text).toContain('diff --git a/src/a.ts b/src/a.ts');
    expect(text.startsWith('diff --git')).toBe(true);
  });

  it('is NotFound when both endpoints are 404 and ParseError for a bad /changes', async () => {
    const h = harness();
    h.route('GET', `${diffPath}/raw_diffs`, json(404, {}));
    h.route('GET', `${diffPath}/changes`, json(404, {}));
    expect(code(await h.provider.pullRequests.diff(repoId, 7))).toBe('NotFound');
    h.route('GET', `${diffPath}/changes`, json(200, { changes: 'x' }));
    expect(code(await h.provider.pullRequests.diff(repoId, 7))).toBe('ParseError');
    h.route('GET', `${diffPath}/changes`, json(200, { changes: [1] }));
    expect(code(await h.provider.pullRequests.diff(repoId, 7))).toBe('ParseError');
  });

  it('propagates other errors and validates input', async () => {
    const h = harness();
    h.route('GET', `${diffPath}/raw_diffs`, json(403, {}));
    expect(code(await h.provider.pullRequests.diff(repoId, 7))).toBe('AuthFailed');
    expect(code(await h.provider.pullRequests.diff(repoId, -1))).toBe('InvalidArgument');
    expect(code(await h.provider.pullRequests.diff({ ...repoId, name: '' }, 7))).toBe(
      'InvalidArgument',
    );
  });
});

describe('issues', () => {
  it('list maps issues and filters', async () => {
    const h = harness();
    h.route('GET', `${projectApi}/issues`, json(200, [payload('issue')], { 'x-next-page': '2' }));
    const page = value(
      await h.provider.issues.list(repoId, {
        state: 'closed',
        assignee: 'ann',
        author: 'bob',
        labels: ['bug', 'p1'],
        search: 'retry',
      }),
    );
    expect(page.items[0]?.key).toBe('#3');
    expect(page.nextCursor).toBe('p2');
    expect(Object.fromEntries(new URL(h.http.requests[0]?.url ?? '').searchParams)).toMatchObject({
      state: 'closed',
      assignee_username: 'ann',
      author_username: 'bob',
      labels: 'bug,p1',
      search: 'retry',
    });
    value(await h.provider.issues.list(repoId, {}));
    expect(new URL(h.http.requests[1]?.url ?? '').searchParams.get('state')).toBe('opened');
    expect(new URL(h.http.requests[1]?.url ?? '').searchParams.has('labels')).toBe(false);
  });

  it('list validates labels, cursor and payload', async () => {
    const h = harness();
    expect(code(await h.provider.issues.list(repoId, { labels: ['a,b'] }))).toBe('InvalidArgument');
    expect(code(await h.provider.issues.list(repoId, { cursor: 'x' }))).toBe('InvalidArgument');
    h.route('GET', `${projectApi}/issues`, json(200, {}));
    expect(code(await h.provider.issues.list(repoId, {}))).toBe('ParseError');
  });

  it('get maps an issue; missing is NotFound', async () => {
    const h = harness();
    h.route('GET', `${projectApi}/issues/3`, json(200, payloadText('issue')));
    expect(value(await h.provider.issues.get(repoId, 3)).title).toBe('Retries missing');
    h.route('GET', `${projectApi}/issues/9`, json(404, {}));
    expect(code(await h.provider.issues.get(repoId, 9))).toBe('NotFound');
    expect(code(await h.provider.issues.get(repoId, 0))).toBe('InvalidArgument');
    expect(code(await h.provider.issues.get({ ...repoId, owner: '' }, 1))).toBe('InvalidArgument');
    h.route('GET', `${projectApi}/issues/4`, json(200, 'null'));
    expect(code(await h.provider.issues.get(repoId, 4))).toBe('ParseError');
  });
});

describe('ciStatus', () => {
  const commit = `${projectApi}/repository/commits`;
  it('resolves a ref, merges statuses and the pipeline url', async () => {
    const h = harness();
    h.route('GET', `${commit}/feature%2Fretry`, json(200, { id: sha }));
    h.route('GET', `${commit}/${sha}/statuses`, json(200, payload('statuses')));
    h.route(
      'GET',
      `${projectApi}/pipelines`,
      json(200, [{ id: 9, status: 'running', web_url: 'https://gitlab.com/p/-/pipelines/9' }]),
    );
    const ci = value(await h.provider.ciStatus(repoId, 'feature/retry'));
    expect(ci.sha).toBe(sha);
    expect(ci.state).toBe('pending');
    expect(ci.url).toBe('https://gitlab.com/p/-/pipelines/9');
    expect(ci.checks).toHaveLength(4);
  });

  it('pages through statuses (at most five pages)', async () => {
    const h = harness();
    h.route('GET', `${commit}/${sha}`, json(200, { id: sha }));
    h.route(
      'GET',
      `${commit}/${sha}/statuses`,
      json(200, [payload('statuses')].flat(), { 'x-next-page': '2' }),
    );
    h.route('GET', `${projectApi}/pipelines`, json(200, []));
    const ci = value(await h.provider.ciStatus(repoId, sha));
    expect(h.seen().filter((s) => s.includes('/statuses'))).toHaveLength(5);
    expect(ci.checks).toHaveLength(20);
    expect(ci.url).toBeNull();
  });

  it('tolerates missing pipelines access, propagates other failures', async () => {
    const h = harness();
    h.route('GET', `${commit}/${sha}`, json(200, { id: sha }));
    h.route('GET', `${commit}/${sha}/statuses`, json(200, []));
    h.route('GET', `${projectApi}/pipelines`, json(403, {}));
    expect(value(await h.provider.ciStatus(repoId, sha)).state).toBe('none');
    h.route('GET', `${projectApi}/pipelines`, json(500, {}));
    expect(code(await h.provider.ciStatus(repoId, sha))).toBe('Io');
    h.route('GET', `${commit}/${sha}/statuses`, json(403, {}));
    expect(code(await h.provider.ciStatus(repoId, sha))).toBe('AuthFailed');
  });

  it('validates the ref and reports unknown refs and bad payloads', async () => {
    const h = harness();
    expect(code(await h.provider.ciStatus(repoId, '  '))).toBe('InvalidArgument');
    h.route('GET', `${commit}/nope`, json(404, {}));
    expect(code(await h.provider.ciStatus(repoId, 'nope'))).toBe('NotFound');
    h.route('GET', `${commit}/odd`, json(200, { id: 5 }));
    expect(code(await h.provider.ciStatus(repoId, 'odd'))).toBe('ParseError');
    expect(code(await h.provider.ciStatus({ ...repoId, name: '' }, 'x'))).toBe('InvalidArgument');
  });
});

describe('templates', () => {
  const t = `${projectApi}/templates/merge_requests`;
  it('lists and fetches templates, naming the default one', async () => {
    const h = harness();
    h.route(
      'GET',
      t,
      json(200, [
        { key: 'Default', name: 'Default' },
        { key: 'Bug fix', name: 'Bug fix' },
      ]),
    );
    h.route('GET', `${t}/Default`, json(200, { name: 'Default', content: '## Summary\r\n' }));
    h.route('GET', `${t}/Bug%20fix`, json(200, { name: 'Bug fix', content: 'Steps' }));
    expect(value(await h.provider.templates(repoId))).toEqual([
      { name: 'default', body: '## Summary\r\n' },
      { name: 'Bug fix', body: 'Steps' },
    ]);
  });

  it('is empty without templates; skips vanished ones; propagates failures', async () => {
    const h = harness();
    h.route('GET', t, json(200, []));
    expect(value(await h.provider.templates(repoId))).toEqual([]);
    h.route('GET', t, json(200, [{ key: 'a' }, { name: 'no key' }, { key: 'b' }]));
    h.route('GET', `${t}/a`, json(404, {}));
    h.route('GET', `${t}/b`, json(200, { content: 'B' }));
    expect(value(await h.provider.templates(repoId))).toEqual([{ name: 'b', body: 'B' }]);
    h.route('GET', `${t}/b`, json(500, {}));
    expect(code(await h.provider.templates(repoId))).toBe('Io');
    h.route('GET', `${t}/b`, json(200, { nope: true }));
    expect(code(await h.provider.templates(repoId))).toBe('ParseError');
    h.route('GET', t, json(404, {}));
    expect(code(await h.provider.templates(repoId))).toBe('NotFound');
    expect(code(await h.provider.templates({ ...repoId, owner: '' }))).toBe('InvalidArgument');
  });

  it('reads at most 20 templates', async () => {
    const h = harness();
    h.route(
      'GET',
      t,
      json(
        200,
        Array.from({ length: 30 }, (_, i) => ({ key: `t${String(i)}` })),
      ),
    );
    h.http.route(/templates\/merge_requests\/t\d+$/, json(200, { content: 'x' }));
    expect(value(await h.provider.templates(repoId))).toHaveLength(20);
  });
});

it('error() helper sanity: failures carry provider details', async () => {
  const h = harness();
  h.route('GET', projectApi, json(404, { message: '404 Project Not Found' }));
  const e = error(await h.provider.repo(repoId));
  expect(e.details['provider']).toBe('gitlab');
  expect(e.details['status']).toBe(404);
});
