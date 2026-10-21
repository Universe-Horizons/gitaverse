import { describe, expect, it } from 'vitest';

import {
  code,
  error,
  harness,
  json,
  lastBody,
  projectApi,
  repoId,
  value,
  type Harness,
} from './__fixtures__/harness.js';
import { obj, payloadText } from './__fixtures__/load.js';

const mr = `${projectApi}/merge_requests`;
const head = 'b3f0c2a9d4e5f60718293a4b5c6d7e8f90a1b2c3';

const spec = {
  title: 'Add retry',
  body: 'Body ✓',
  head: { branch: 'feature/retry' },
  base: 'main',
  draft: false,
  reviewers: [] as string[],
  assignees: [] as string[],
  labels: [] as string[],
};

function users(h: Harness): void {
  h.http.route(
    (r) => new URL(r.url).pathname.endsWith('/api/v4/users'),
    (r) => {
      const name = new URL(r.url).searchParams.get('username') ?? '';
      const ids: Record<string, number> = { ann: 1, bob: 2 };
      return json(200, ids[name] === undefined ? [] : [{ id: ids[name], username: name }]);
    },
  );
}

describe('createRepo and forks.create', () => {
  it('creates a repository in the user namespace', async () => {
    const h = harness();
    h.route('POST', 'projects', json(201, payloadText('project')));
    const r = value(
      await h.provider.createRepo({
        name: 'app',
        description: 'The app',
        private: true,
        initialize: true,
      }),
    );
    expect(r.id.name).toBe('app');
    expect(lastBody(h)).toEqual({
      name: 'app',
      path: 'app',
      visibility: 'private',
      initialize_with_readme: true,
      description: 'The app',
    });
    expect(h.http.requests[0]?.headers?.['content-type']).toBe('application/json');
  });

  it('creates in a group by namespace id and maps duplicates and validation errors', async () => {
    const h = harness();
    h.route('GET', 'namespaces/acme%2Fplatform', json(200, { id: 7 }));
    h.route('POST', 'projects', json(201, payloadText('project')));
    value(await h.provider.createRepo({ name: 'app', owner: 'acme/platform', private: false }));
    expect(lastBody(h)).toMatchObject({
      namespace_id: 7,
      visibility: 'public',
      initialize_with_readme: false,
    });

    h.route('POST', 'projects', json(400, { message: { name: ['has already been taken'] } }));
    const dup = error(await h.provider.createRepo({ name: 'app', private: true }));
    expect(dup.code).toBe('PreconditionFailed');
    expect(dup.details['reason']).toBe('alreadyExists');
    h.route('POST', 'projects', json(400, { message: { path: ['is invalid'] } }));
    expect(code(await h.provider.createRepo({ name: '???', private: true }))).toBe(
      'InvalidArgument',
    );
  });

  it('validates the name and namespace', async () => {
    const h = harness();
    expect(code(await h.provider.createRepo({ name: '  ', private: true }))).toBe(
      'InvalidArgument',
    );
    h.route('GET', 'namespaces/nope', json(404, {}));
    expect(code(await h.provider.createRepo({ name: 'x', owner: 'nope', private: true }))).toBe(
      'NotFound',
    );
    h.route('GET', 'namespaces/odd', json(200, { id: 'x' }));
    expect(code(await h.provider.createRepo({ name: 'x', owner: 'odd', private: true }))).toBe(
      'ParseError',
    );
    expect(h.seen().some((s) => s.startsWith('POST'))).toBe(false);
  });

  it('forks into a namespace under a new name; a duplicate is alreadyExists', async () => {
    const h = harness();
    h.route('POST', `${projectApi}/fork`, json(201, payloadText('project-fork')));
    value(await h.provider.forks.create(repoId, { owner: 'bob', name: 'app2' }));
    expect(lastBody(h)).toEqual({ namespace_path: 'bob', name: 'app2', path: 'app2' });
    value(await h.provider.forks.create(repoId, {}));
    expect(lastBody(h)).toEqual({});
    h.route(
      'POST',
      `${projectApi}/fork`,
      json(409, { message: 'Project namespace name has already been taken' }),
    );
    expect(error(await h.provider.forks.create(repoId, {})).details['reason']).toBe(
      'alreadyExists',
    );
    expect(code(await h.provider.forks.create(repoId, { name: ' ' }))).toBe('InvalidArgument');
    h.route('POST', `${projectApi}/fork`, json(201, []));
    expect(code(await h.provider.forks.create(repoId, {}))).toBe('ParseError');
    expect(code(await h.provider.forks.create({ ...repoId, owner: '' }, {}))).toBe(
      'InvalidArgument',
    );
  });
});

describe('pullRequests.create', () => {
  it('creates a merge request with labels, assignees and reviewers', async () => {
    const h = harness();
    users(h);
    h.route('POST', mr, json(201, payloadText('mr-open')));
    h.route('GET', `${mr}/7/approvals`, json(200, {}));
    const pr = value(
      await h.provider.pullRequests.create(repoId, {
        ...spec,
        labels: ['backend', 'ui'],
        assignees: ['ann'],
        reviewers: ['bob'],
      }),
    );
    expect(pr.number).toBe(7);
    expect(lastBody(h)).toEqual({
      source_branch: 'feature/retry',
      target_branch: 'main',
      title: 'Add retry',
      description: 'Body ✓',
      labels: 'backend,ui',
      assignee_ids: [1],
      reviewer_ids: [2],
    });
  });

  it('drafts get a "Draft: " prefix exactly once', async () => {
    const h = harness();
    h.route('POST', mr, json(201, payloadText('mr-open')));
    value(await h.provider.pullRequests.create(repoId, { ...spec, draft: true }));
    expect(lastBody(h)['title']).toBe('Draft: Add retry');
    value(
      await h.provider.pullRequests.create(repoId, {
        ...spec,
        draft: true,
        title: 'draft: Already',
      }),
    );
    expect(lastBody(h)['title']).toBe('draft: Already');
    value(await h.provider.pullRequests.create(repoId, { ...spec, draft: false, title: 'Plain' }));
    expect(lastBody(h)['title']).toBe('Plain');
  });

  it('a fork head is created in the fork against the base project id', async () => {
    const h = harness();
    h.route('GET', projectApi, json(200, payloadText('project')));
    h.route('POST', 'projects/bob%2Fapp/merge_requests', json(201, payloadText('mr-fork-draft')));
    h.route('GET', 'projects/77', json(200, payloadText('project-fork')));
    const pr = value(
      await h.provider.pullRequests.create(repoId, {
        ...spec,
        head: { branch: 'typo', repo: { host: 'gitlab.com', owner: 'bob', name: 'app' } },
      }),
    );
    expect(pr.head.repo?.owner).toBe('bob');
    const post = h.http.requests.find((q) => q.method === 'POST');
    expect(JSON.parse(String(post?.body))).toMatchObject({
      target_project_id: 42,
      source_branch: 'typo',
    });
  });

  it('a head repo equal to the base (any case) is a same-repository request', async () => {
    const h = harness();
    h.route('POST', mr, json(201, payloadText('mr-open')));
    value(
      await h.provider.pullRequests.create(repoId, {
        ...spec,
        head: { branch: 'x', repo: { host: 'gitlab.com', owner: 'ACME/Platform', name: 'App' } },
      }),
    );
    expect(lastBody(h)['target_project_id']).toBeUndefined();
  });

  it('fork failures: unreadable base project, unusable ids, invalid fork path', async () => {
    const h = harness();
    const fork = { host: 'gitlab.com', owner: 'bob', name: 'app' };
    h.route('GET', projectApi, json(404, {}));
    expect(
      code(
        await h.provider.pullRequests.create(repoId, {
          ...spec,
          head: { branch: 'x', repo: fork },
        }),
      ),
    ).toBe('NotFound');
    h.route('GET', projectApi, json(200, { id: 'x' }));
    expect(
      code(
        await h.provider.pullRequests.create(repoId, {
          ...spec,
          head: { branch: 'x', repo: fork },
        }),
      ),
    ).toBe('ParseError');
    expect(
      code(
        await h.provider.pullRequests.create(repoId, {
          ...spec,
          head: { branch: 'x', repo: { ...fork, name: '..' } },
        }),
      ),
    ).toBe('InvalidArgument');
  });

  it('a duplicate open merge request is PreconditionFailed/alreadyExists', async () => {
    const h = harness();
    h.route(
      'POST',
      mr,
      json(409, {
        message: ['Another open merge request already exists for this source branch: !7'],
      }),
    );
    const e = error(await h.provider.pullRequests.create(repoId, spec));
    expect(e.code).toBe('PreconditionFailed');
    expect(e.details['reason']).toBe('alreadyExists');
    h.route('POST', mr, json(409, { message: 'whatever' }));
    expect(error(await h.provider.pullRequests.create(repoId, spec)).details['reason']).toBe(
      'alreadyExists',
    );
    h.route('POST', mr, json(403, {}));
    expect(code(await h.provider.pullRequests.create(repoId, spec))).toBe('AuthFailed');
  });

  it('validates input before any request', async () => {
    const h = harness();
    users(h);
    expect(code(await h.provider.pullRequests.create(repoId, { ...spec, title: ' ' }))).toBe(
      'InvalidArgument',
    );
    expect(code(await h.provider.pullRequests.create(repoId, { ...spec, base: '' }))).toBe(
      'InvalidArgument',
    );
    expect(
      code(await h.provider.pullRequests.create(repoId, { ...spec, head: { branch: ' ' } })),
    ).toBe('InvalidArgument');
    expect(code(await h.provider.pullRequests.create(repoId, { ...spec, labels: ['a,b'] }))).toBe(
      'InvalidArgument',
    );
    expect(
      error(await h.provider.pullRequests.create(repoId, { ...spec, assignees: ['ghost'] }))
        .details['user'],
    ).toBe('ghost');
    expect(code(await h.provider.pullRequests.create(repoId, { ...spec, reviewers: [' '] }))).toBe(
      'InvalidArgument',
    );
    expect(
      code(
        await h.provider.pullRequests.create(repoId, {
          ...spec,
          assignees: Array.from({ length: 51 }, (_, i) => `u${String(i)}`),
        }),
      ),
    ).toBe('InvalidArgument');
    expect(h.seen().some((s) => s.startsWith('POST'))).toBe(false);
  });

  it('user lookups are exact (case-insensitive) matches and failures propagate', async () => {
    const h = harness();
    h.http.route(
      /\/users\?/,
      json(200, [
        { id: 9, username: 'ann-other' },
        { id: 1, username: 'Ann' },
      ]),
    );
    h.route('POST', mr, json(201, payloadText('mr-open')));
    value(await h.provider.pullRequests.create(repoId, { ...spec, assignees: ['ann'] }));
    expect(lastBody(h)['assignee_ids']).toEqual([1]);
    const bad = harness();
    bad.http.route(/\/users\?/, json(500, {}));
    expect(
      code(await bad.provider.pullRequests.create(repoId, { ...spec, assignees: ['ann'] })),
    ).toBe('Io');
  });
});

describe('pullRequests.merge', () => {
  const merged = { ...obj('mr-merged'), merge_commit_sha: 'f'.repeat(40) };

  it('merges with a head guard and returns the merge commit', async () => {
    const h = harness();
    h.route('PUT', `${mr}/7/merge`, json(200, merged));
    const r = value(
      await h.provider.pullRequests.merge(repoId, 7, {
        method: 'merge',
        expectedHeadSha: head.toUpperCase(),
        title: 'T',
        message: 'M',
        deleteBranch: true,
      }),
    );
    expect(r).toEqual({ merged: true, sha: 'f'.repeat(40) });
    expect(lastBody(h)).toEqual({
      sha: head,
      merge_commit_message: 'T\n\nM',
      should_remove_source_branch: true,
    });
  });

  it('resolves an abbreviated head guard to the full sha (GitLab compares exactly)', async () => {
    const h = harness();
    h.route('GET', `${mr}/7`, json(200, { sha: head }));
    h.route('PUT', `${mr}/7/merge`, json(200, merged));
    value(
      await h.provider.pullRequests.merge(repoId, 7, {
        method: 'squash',
        expectedHeadSha: head.slice(0, 7).toUpperCase(),
      }),
    );
    expect(lastBody(h)).toEqual({ sha: head, squash: true });

    const moved = harness();
    moved.route('GET', `${mr}/7`, json(200, { sha: 'd'.repeat(40) }));
    const e = error(
      await moved.provider.pullRequests.merge(repoId, 7, {
        method: 'merge',
        expectedHeadSha: head.slice(0, 7),
      }),
    );
    expect(e.code).toBe('PreconditionFailed');
    expect(e.details['reason']).toBe('headChanged');
    expect(moved.seen().some((s) => s.startsWith('PUT'))).toBe(false);

    const full = harness();
    full.route('PUT', `${mr}/7/merge`, json(200, merged));
    value(
      await full.provider.pullRequests.merge(repoId, 7, { method: 'merge', expectedHeadSha: head }),
    );
    expect(full.seen().some((s) => s.startsWith('GET'))).toBe(false);
  });

  it('squash sets squash fields; the squash commit is reported when there is no merge commit', async () => {
    const h = harness();
    h.route(
      'PUT',
      `${mr}/7/merge`,
      json(200, { state: 'merged', squash_commit_sha: 'a'.repeat(40) }),
    );
    const r = value(
      await h.provider.pullRequests.merge(repoId, 7, { method: 'squash', message: 'only message' }),
    );
    expect(r).toEqual({ merged: true, sha: 'a'.repeat(40) });
    expect(lastBody(h)).toEqual({ squash: true, squash_commit_message: 'only message' });
    h.route('PUT', `${mr}/7/merge`, json(200, { state: 'opened' }));
    expect(value(await h.provider.pullRequests.merge(repoId, 7, { method: 'merge' }))).toEqual({
      merged: false,
      sha: null,
    });
  });

  it('maps merge refusals: head changed, not mergeable, draft, unknown', async () => {
    const h = harness();
    h.route(
      'PUT',
      `${mr}/7/merge`,
      json(409, { message: 'SHA does not match HEAD of source branch' }),
    );
    const changed = error(
      await h.provider.pullRequests.merge(repoId, 7, { method: 'merge', expectedHeadSha: head }),
    );
    expect(changed.code).toBe('PreconditionFailed');
    expect(changed.details['reason']).toBe('headChanged');
    h.route('PUT', `${mr}/7/merge`, json(405, { message: '405 Method Not Allowed' }));
    expect(
      error(await h.provider.pullRequests.merge(repoId, 7, { method: 'merge' })).details['reason'],
    ).toBe('notMergeable');
    h.route('PUT', `${mr}/7/merge`, json(406, { message: 'Branch cannot be merged' }));
    expect(
      error(await h.provider.pullRequests.merge(repoId, 7, { method: 'merge' })).details['reason'],
    ).toBe('notMergeable');
    h.route('PUT', `${mr}/7/merge`, json(405, { message: 'Cannot merge a draft merge request' }));
    expect(
      error(await h.provider.pullRequests.merge(repoId, 7, { method: 'merge' })).details['reason'],
    ).toBe('draft');
    h.route('PUT', `${mr}/7/merge`, json(404, {}));
    expect(code(await h.provider.pullRequests.merge(repoId, 7, { method: 'merge' }))).toBe(
      'NotFound',
    );
  });

  it('validates number and sha', async () => {
    const h = harness();
    expect(code(await h.provider.pullRequests.merge(repoId, 0, { method: 'merge' }))).toBe(
      'InvalidArgument',
    );
    expect(
      code(
        await h.provider.pullRequests.merge(repoId, 7, { method: 'merge', expectedHeadSha: 'xyz' }),
      ),
    ).toBe('InvalidArgument');
    expect(
      code(await h.provider.pullRequests.merge({ ...repoId, owner: '' }, 7, { method: 'merge' })),
    ).toBe('InvalidArgument');
    expect(h.http.requests).toHaveLength(0);
  });

  it('rebase: rebases, waits for the rebase, then merges the new head', async () => {
    const h = harness();
    const newHead = 'c'.repeat(40);
    let polls = 0;
    h.route('GET', `${mr}/7`, () =>
      polls++ === 0
        ? json(200, { sha: head })
        : polls < 3
          ? json(200, { sha: head, rebase_in_progress: true })
          : json(200, { sha: newHead, rebase_in_progress: false, merge_error: null }),
    );
    h.route('PUT', `${mr}/7/rebase`, json(202, { rebase_in_progress: true }));
    h.route('PUT', `${mr}/7/merge`, json(200, merged));
    const p = h.provider.pullRequests.merge(repoId, 7, {
      method: 'rebase',
      expectedHeadSha: head.slice(0, 10),
    });
    for (let i = 0; i < 5; i++) await h.clock.advance(1000);
    expect(value(await p).merged).toBe(true);
    expect(lastBody(h)['sha']).toBe(newHead);
    expect(lastBody(h)['squash']).toBeUndefined();
    expect(
      h
        .seen()
        .filter((s) => s.startsWith('PUT'))
        .map((s) => s.split('/').pop()),
    ).toEqual(['rebase', 'merge']);
  });

  it('rebase: refuses when the head moved, reports rebase failures and a stuck rebase', async () => {
    const h = harness();
    h.route('GET', `${mr}/7`, json(200, { sha: 'd'.repeat(40) }));
    const moved = error(
      await h.provider.pullRequests.merge(repoId, 7, { method: 'rebase', expectedHeadSha: head }),
    );
    expect(moved.details['reason']).toBe('headChanged');
    expect(h.seen().some((s) => s.startsWith('PUT'))).toBe(false);

    const f = harness();
    f.route(
      'GET',
      `${mr}/7`,
      json(200, { sha: head, rebase_in_progress: false, merge_error: 'Rebase failed: conflict' }),
    );
    f.route('PUT', `${mr}/7/rebase`, json(202, {}));
    const failed = error(await f.provider.pullRequests.merge(repoId, 7, { method: 'rebase' }));
    expect(failed.details['reason']).toBe('notMergeable');
    expect(failed.message.fallback).toContain('conflict');

    const s = harness();
    s.route('GET', `${mr}/7`, json(200, { sha: head, rebase_in_progress: true }));
    s.route('PUT', `${mr}/7/rebase`, json(202, {}));
    const p = s.provider.pullRequests.merge(repoId, 7, { method: 'rebase' });
    for (let i = 0; i < 25; i++) await s.clock.advance(1000);
    const stuck = error(await p);
    expect(stuck.details['reason']).toBe('rebaseInProgress');
    expect(stuck.retryable).toBe(true);
  });

  it('rebase: start failures, bad payloads and cancellation while waiting', async () => {
    const h = harness();
    h.route('GET', `${mr}/7`, json(200, { sha: head }));
    h.route('PUT', `${mr}/7/rebase`, json(403, {}));
    expect(code(await h.provider.pullRequests.merge(repoId, 7, { method: 'rebase' }))).toBe(
      'AuthFailed',
    );
    h.route('PUT', `${mr}/7/rebase`, json(202, {}));
    h.route('GET', `${mr}/7`, json(200, { rebase_in_progress: false }));
    expect(code(await h.provider.pullRequests.merge(repoId, 7, { method: 'rebase' }))).toBe(
      'ParseError',
    );
    h.route('GET', `${mr}/7`, json(404, {}));
    expect(code(await h.provider.pullRequests.merge(repoId, 7, { method: 'rebase' }))).toBe(
      'NotFound',
    );

    const c = harness();
    c.route('GET', `${mr}/7`, json(200, { sha: head, rebase_in_progress: true }));
    c.route('PUT', `${mr}/7/rebase`, json(202, {}));
    const ac = new AbortController();
    const p = c.provider.pullRequests.merge(repoId, 7, { method: 'rebase' }, { signal: ac.signal });
    await c.clock.advance(1500);
    ac.abort();
    expect(code(await p)).toBe('Cancelled');
  });

  it('rebase: a failing poll request propagates', async () => {
    const h = harness();
    let n = 0;
    h.route('GET', `${mr}/7`, () => (n++ === 0 ? json(200, { sha: head }) : json(403, {})));
    h.route('PUT', `${mr}/7/rebase`, json(202, {}));
    expect(
      code(
        await h.provider.pullRequests.merge(repoId, 7, { method: 'rebase', expectedHeadSha: head }),
      ),
    ).toBe('AuthFailed');
    // Without a head guard there is no pre-check: the first GET is already a poll.
    const u = harness();
    u.route('GET', `${mr}/7`, json(403, {}));
    u.route('PUT', `${mr}/7/rebase`, json(202, {}));
    expect(code(await u.provider.pullRequests.merge(repoId, 7, { method: 'rebase' }))).toBe(
      'AuthFailed',
    );
    expect(u.seen().filter((s) => s.startsWith('PUT'))).toHaveLength(1);
  });
});

describe('pullRequests.review', () => {
  const base = `${mr}/7`;
  const comment = { path: 'src/a.ts', line: 12, side: 'right' as const, body: 'nit' };

  it('approves with an optional note', async () => {
    const h = harness();
    h.route('GET', base, json(200, payloadText('mr-open')));
    h.route('POST', `${base}/notes`, json(201, { id: 555 }));
    h.route('POST', `${base}/approve`, json(201, {}));
    const r = value(
      await h.provider.pullRequests.review(repoId, 7, {
        event: 'approve',
        body: 'LGTM',
        comments: [],
      }),
    );
    expect(r.state).toBe('approve');
    expect(r.id).toBe('555');
    expect(r.webUrl).toBe('https://gitlab.com/acme/platform/app/-/merge_requests/7#note_555');
    expect(h.seen().map((s) => s.split(' ')[0])).toEqual(['GET', 'POST', 'POST']);
    const bare = value(
      await h.provider.pullRequests.review(repoId, 7, {
        event: 'approve',
        body: '  ',
        comments: [],
      }),
    );
    expect(bare.id).toBe('approve:7');
    expect(bare.webUrl).toBe('https://gitlab.com/acme/platform/app/-/merge_requests/7');
  });

  it('posts line comments as discussions with positions and suggestions, then the note', async () => {
    const h = harness();
    h.route('GET', base, json(200, payloadText('mr-open')));
    let id = 100;
    h.route('POST', `${base}/discussions`, () => json(201, { id: 'abc', notes: [{ id: ++id }] }));
    h.route('POST', `${base}/notes`, json(201, { id: 200 }));
    const r = value(
      await h.provider.pullRequests.review(repoId, 7, {
        event: 'comment',
        body: 'Summary',
        comments: [
          comment,
          { ...comment, side: 'left', line: 3, body: 'old side' },
          { ...comment, body: 'fix', suggestion: 'a ``` b\nc' },
        ],
      }),
    );
    expect(r).toMatchObject({ id: '200', state: 'comment' });
    const discussions = h.http.requests.filter((q) => q.url.endsWith('/discussions'));
    expect(discussions).toHaveLength(3);
    const bodies = discussions.map(
      (q) => JSON.parse(String(q.body)) as { body: string; position: Record<string, unknown> },
    );
    expect(bodies[0]?.position).toEqual({
      position_type: 'text',
      base_sha: '1'.repeat(40),
      start_sha: '2'.repeat(40),
      head_sha: head,
      old_path: 'src/a.ts',
      new_path: 'src/a.ts',
      new_line: 12,
    });
    expect(bodies[1]?.position['old_line']).toBe(3);
    expect(bodies[1]?.position['new_line']).toBeUndefined();
    expect(bodies[2]?.body).toBe('fix\n\n````suggestion:-0+0\na ``` b\nc\n````');
  });

  it('a comment without body uses the last discussion note as id', async () => {
    const h = harness();
    h.route('GET', base, json(200, payloadText('mr-open')));
    h.route('POST', `${base}/discussions`, json(201, { notes: [{ id: 9 }] }));
    const r = value(
      await h.provider.pullRequests.review(repoId, 7, {
        event: 'comment',
        body: '',
        comments: [comment],
      }),
    );
    expect(r.id).toBe('9');
  });

  it('requestChanges is Unsupported and sends nothing', async () => {
    const h = harness();
    const e = error(
      await h.provider.pullRequests.review(repoId, 7, {
        event: 'requestChanges',
        body: 'no',
        comments: [],
      }),
    );
    expect(e.code).toBe('Unsupported');
    expect(e.details['feature']).toBe('review.requestChanges');
    expect(h.http.requests).toHaveLength(0);
  });

  it('validates input before any request', async () => {
    const h = harness();
    const review = (spec: Parameters<typeof h.provider.pullRequests.review>[2]) =>
      h.provider.pullRequests.review(repoId, 7, spec);
    expect(code(await review({ event: 'comment', body: ' ', comments: [] }))).toBe(
      'InvalidArgument',
    );
    expect(
      code(await review({ event: 'comment', body: '', comments: [{ ...comment, line: 0 }] })),
    ).toBe('InvalidArgument');
    expect(
      code(await review({ event: 'comment', body: '', comments: [{ ...comment, line: 1.5 }] })),
    ).toBe('InvalidArgument');
    expect(
      code(await review({ event: 'comment', body: '', comments: [{ ...comment, path: '' }] })),
    ).toBe('InvalidArgument');
    expect(
      code(
        await review({
          event: 'comment',
          body: '',
          comments: [{ ...comment, side: 'left', suggestion: 'x' }],
        }),
      ),
    ).toBe('InvalidArgument');
    expect(
      code(
        await h.provider.pullRequests.review(repoId, 0, {
          event: 'approve',
          body: '',
          comments: [],
        }),
      ),
    ).toBe('InvalidArgument');
    expect(
      code(
        await h.provider.pullRequests.review({ ...repoId, owner: '' }, 7, {
          event: 'approve',
          body: '',
          comments: [],
        }),
      ),
    ).toBe('InvalidArgument');
    expect(h.http.requests).toHaveLength(0);
  });

  it('line comments need diff refs', async () => {
    const h = harness();
    h.route('GET', base, json(200, { ...obj('mr-open'), diff_refs: null }));
    expect(
      error(
        await h.provider.pullRequests.review(repoId, 7, {
          event: 'comment',
          body: '',
          comments: [comment],
        }),
      ).details['reason'],
    ).toBe('noDiff');
    h.route('GET', base, json(404, {}));
    expect(
      code(
        await h.provider.pullRequests.review(repoId, 7, {
          event: 'approve',
          body: '',
          comments: [],
        }),
      ),
    ).toBe('NotFound');
  });

  it('a failure part way reports how many comments were posted', async () => {
    const h = harness();
    h.route('GET', base, json(200, payloadText('mr-open')));
    let n = 0;
    h.route('POST', `${base}/discussions`, () =>
      n++ < 2 ? json(201, { notes: [{ id: n }] }) : json(400, { message: 'line_code invalid' }),
    );
    const e = error(
      await h.provider.pullRequests.review(repoId, 7, {
        event: 'comment',
        body: 'x',
        comments: [comment, comment, comment],
      }),
    );
    expect(e.code).toBe('InvalidArgument');
    expect(e.details['postedComments']).toBe(2);
    expect(h.seen().some((s) => s.includes('/notes'))).toBe(false);

    const g = harness();
    g.route('GET', base, json(200, payloadText('mr-open')));
    g.route('POST', `${base}/notes`, json(500, {}));
    expect(
      error(
        await g.provider.pullRequests.review(repoId, 7, {
          event: 'approve',
          body: 'x',
          comments: [],
        }),
      ).details['postedComments'],
    ).toBe(0);

    const a = harness();
    a.route('GET', base, json(200, payloadText('mr-open')));
    a.route('POST', `${base}/approve`, json(401, { message: '401 Unauthorized' }));
    const denied = error(
      await a.provider.pullRequests.review(repoId, 7, {
        event: 'approve',
        body: '',
        comments: [],
      }),
    );
    expect(denied.code).toBe('AuthFailed');
    expect(denied.details['postedSummary']).toBe(false);
    a.route('POST', `${base}/notes`, json(201, { id: 5 }));
    const afterNote = error(
      await a.provider.pullRequests.review(repoId, 7, {
        event: 'approve',
        body: 'LGTM',
        comments: [],
      }),
    );
    expect(afterNote.details['postedSummary']).toBe(true);
    expect(afterNote.details['postedComments']).toBe(0);
  });
});

describe('issues.create and update', () => {
  it('creates an issue with labels and assignees', async () => {
    const h = harness();
    users(h);
    h.route('POST', `${projectApi}/issues`, json(201, payloadText('issue')));
    const issue = value(
      await h.provider.issues.create(repoId, {
        title: 'T',
        body: 'B',
        labels: ['bug', 'p1'],
        assignees: ['ann'],
      }),
    );
    expect(issue.number).toBe(3);
    expect(lastBody(h)).toEqual({
      title: 'T',
      description: 'B',
      labels: 'bug,p1',
      assignee_ids: [1],
    });
    value(
      await h.provider.issues.create(repoId, { title: 'T', body: '', labels: [], assignees: [] }),
    );
    expect(lastBody(h)).toEqual({ title: 'T', description: '' });
  });

  it('validates the title, labels and assignees', async () => {
    const h = harness();
    users(h);
    expect(
      code(
        await h.provider.issues.create(repoId, { title: ' ', body: '', labels: [], assignees: [] }),
      ),
    ).toBe('InvalidArgument');
    expect(
      code(
        await h.provider.issues.create(repoId, {
          title: 'T',
          body: '',
          labels: ['a,b'],
          assignees: [],
        }),
      ),
    ).toBe('InvalidArgument');
    expect(
      code(
        await h.provider.issues.create(repoId, {
          title: 'T',
          body: '',
          labels: [],
          assignees: ['ghost'],
        }),
      ),
    ).toBe('InvalidArgument');
    expect(
      code(
        await h.provider.issues.create(
          { ...repoId, owner: '' },
          { title: 'T', body: '', labels: [], assignees: [] },
        ),
      ),
    ).toBe('InvalidArgument');
    expect(h.seen().some((s) => s.startsWith('POST'))).toBe(false);
    h.route('POST', `${projectApi}/issues`, json(400, { message: 'title is missing' }));
    expect(
      code(
        await h.provider.issues.create(repoId, { title: 'T', body: '', labels: [], assignees: [] }),
      ),
    ).toBe('InvalidArgument');
  });

  it('updates: close, reopen, rename, clear labels and assignees', async () => {
    const h = harness();
    users(h);
    h.route(
      'PUT',
      `${projectApi}/issues/3`,
      json(200, { ...obj('issue'), state: 'closed', title: 'Done' }),
    );
    const issue = value(
      await h.provider.issues.update(repoId, 3, { state: 'closed', title: 'Done' }),
    );
    expect(issue.state).toBe('closed');
    expect(lastBody(h)).toEqual({ title: 'Done', state_event: 'close' });
    value(
      await h.provider.issues.update(repoId, 3, {
        state: 'open',
        body: 'b',
        labels: [],
        assignees: [],
      }),
    );
    expect(lastBody(h)).toEqual({
      description: 'b',
      state_event: 'reopen',
      labels: '',
      assignee_ids: [],
    });
    value(await h.provider.issues.update(repoId, 3, { assignees: ['bob'] }));
    expect(lastBody(h)).toEqual({ assignee_ids: [2] });
    value(await h.provider.issues.update(repoId, 3, {}));
    expect(lastBody(h)).toEqual({});
  });

  it('update validates and maps errors', async () => {
    const h = harness();
    expect(code(await h.provider.issues.update(repoId, 0, {}))).toBe('InvalidArgument');
    expect(code(await h.provider.issues.update(repoId, 3, { title: ' ' }))).toBe('InvalidArgument');
    expect(code(await h.provider.issues.update(repoId, 3, { labels: ['x,y'] }))).toBe(
      'InvalidArgument',
    );
    expect(code(await h.provider.issues.update(repoId, 3, { assignees: ['ghost'] }))).toBe('Io');
    expect(code(await h.provider.issues.update({ ...repoId, owner: '' }, 3, {}))).toBe(
      'InvalidArgument',
    );
    h.route('PUT', `${projectApi}/issues/9`, json(404, {}));
    expect(code(await h.provider.issues.update(repoId, 9, { state: 'closed' }))).toBe('NotFound');
    h.route('PUT', `${projectApi}/issues/8`, json(200, []));
    expect(code(await h.provider.issues.update(repoId, 8, {}))).toBe('ParseError');
  });
});

describe('uploadSshKey', () => {
  const key =
    'ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIOMqqnkVzrm0SdG6UOoqKLsabgH5C9okWi0dh2l9GKJl ann@laptop';

  it('uploads a key and returns its id', async () => {
    const h = harness();
    h.route('POST', 'user/keys', json(201, { id: 1234, title: 'Laptop', key }));
    expect(value(await h.provider.uploadSshKey(' Laptop ', `${key}\n`))).toEqual({
      id: '1234',
      title: 'Laptop',
    });
    expect(lastBody(h)).toEqual({ title: 'Laptop', key });
    h.route('POST', 'user/keys', json(201, { id: 'k-1' }));
    expect(value(await h.provider.uploadSshKey('T', 'ssh-rsa AAAAB3Nza==')).title).toBe('T');
  });

  it('refuses keys and titles that could carry extra lines or garbage', async () => {
    const h = harness();
    for (const bad of [
      '',
      'not a key',
      `${key}\nssh-rsa AAAA`,
      `${key}\rx`,
      'ssh-ed25519 ***',
      '-----BEGIN OPENSSH PRIVATE KEY-----',
      'ssh-ed25519',
    ]) {
      expect(code(await h.provider.uploadSshKey('T', bad))).toBe('InvalidArgument');
    }
    expect(code(await h.provider.uploadSshKey('', key))).toBe('InvalidArgument');
    expect(code(await h.provider.uploadSshKey('a\nb', key))).toBe('InvalidArgument');
    expect(code(await h.provider.uploadSshKey('x'.repeat(256), key))).toBe('InvalidArgument');
    expect(h.http.requests).toHaveLength(0);
  });

  it('maps duplicates, auth failures and odd answers', async () => {
    const h = harness();
    h.route(
      'POST',
      'user/keys',
      json(400, { message: { fingerprint_sha256: ['has already been taken'] } }),
    );
    expect(error(await h.provider.uploadSshKey('T', key)).details['reason']).toBe('alreadyExists');
    h.route('POST', 'user/keys', json(401, {}));
    expect(code(await h.provider.uploadSshKey('T', key))).toBe('AuthFailed');
    h.route('POST', 'user/keys', json(201, {}));
    expect(code(await h.provider.uploadSshKey('T', key))).toBe('ParseError');
  });

  it('a private key never reaches the wire or the logs', async () => {
    const h = harness();
    await h.provider.uploadSshKey('T', '-----BEGIN OPENSSH PRIVATE KEY-----\nSECRETBYTES');
    expect(h.http.requests).toHaveLength(0);
    expect(JSON.stringify(h.logger.records)).not.toContain('SECRETBYTES');
  });
});
