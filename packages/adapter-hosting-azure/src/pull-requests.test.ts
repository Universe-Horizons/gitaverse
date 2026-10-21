import { describe, expect, it } from 'vitest';

import { AppError } from '@git-averse/kernel';
import { FakeClock, eventually } from '@git-averse/testing';

import { sha } from './__fixtures__/fake-azure.js';
import { HangingClock, makeHarness, must, repo } from './__fixtures__/harness.js';
import type { HostedPrSpec } from './hosting-types.js';

const code = (r: { ok: boolean; error?: { code: string } }): string =>
  r.ok ? 'ok' : (r.error?.code ?? '?');
const reason = (r: { ok: boolean; error?: { details: Record<string, unknown> } }): unknown =>
  r.ok ? undefined : r.error?.details['reason'];

const spec: HostedPrSpec = {
  title: 'New feature',
  body: 'Body ünï',
  head: { branch: 'topic' },
  base: 'main',
  draft: false,
  reviewers: [],
  assignees: [],
  labels: [],
};

describe('pullRequests.list', () => {
  it('lists open pull requests by default and maps the query to Azure criteria', async () => {
    const h = makeHarness();
    const page = must(await h.provider.pullRequests.list(repo, {}));
    expect(page.items.map((p) => p.number)).toEqual([7]);
    expect(page.nextCursor).toBeNull();
    const q = h.azure.log.at(-1)?.query;
    expect(q?.get('searchCriteria.status')).toBe('active');
    expect(q?.get('$top')).toBe('31');
    expect(q?.get('api-version')).toBe('7.1');
  });

  it.each([
    ['open', [7]],
    ['closed', [8]],
    ['merged', [9]],
    ['all', [9, 8, 7]],
  ] as const)('state %s', async (state, numbers) => {
    const h = makeHarness();
    const page = must(await h.provider.pullRequests.list(repo, { state }));
    expect(page.items.map((p) => p.number)).toEqual(numbers);
  });

  it('filters by head and base branch, including the owner:branch form', async () => {
    const h = makeHarness();
    expect(
      must(await h.provider.pullRequests.list(repo, { head: 'feature' })).items.map(
        (p) => p.number,
      ),
    ).toEqual([7]);
    expect(
      must(await h.provider.pullRequests.list(repo, { head: 'someone:feature' })).items.map(
        (p) => p.number,
      ),
    ).toEqual([7]);
    expect(must(await h.provider.pullRequests.list(repo, { head: 'nope' })).items).toEqual([]);
    expect(
      must(await h.provider.pullRequests.list(repo, { base: 'main', state: 'all' })).items,
    ).toHaveLength(3);
    expect(h.azure.log.at(-1)?.query.get('searchCriteria.targetRefName')).toBe('refs/heads/main');
  });

  it('sends GUID authors and reviewers to the server, filters logins and names locally', async () => {
    const h = makeHarness();
    await h.provider.pullRequests.list(repo, {
      author: '55555555-5555-4555-8555-555555555555',
      reviewer: '66666666-6666-4666-8666-666666666666',
    });
    const q = h.azure.log.at(-1)?.query;
    expect(q?.get('searchCriteria.creatorId')).toBe('55555555-5555-4555-8555-555555555555');
    expect(q?.get('searchCriteria.reviewerId')).toBe('66666666-6666-4666-8666-666666666666');
    expect(
      must(await h.provider.pullRequests.list(repo, { author: 'ADA@example.com' })).items,
    ).toHaveLength(1);
    expect(
      must(await h.provider.pullRequests.list(repo, { author: 'Ada Lovelace' })).items,
    ).toHaveLength(1);
    expect(must(await h.provider.pullRequests.list(repo, { author: 'nobody' })).items).toHaveLength(
      0,
    );
    expect(h.azure.log.at(-1)?.query.has('searchCriteria.creatorId')).toBe(false);
    expect(
      must(await h.provider.pullRequests.list(repo, { reviewer: 'grace@example.com' })).items,
    ).toHaveLength(1);
    expect(
      must(await h.provider.pullRequests.list(repo, { reviewer: 'nobody' })).items,
    ).toHaveLength(0);
  });

  it('searches titles case-insensitively', async () => {
    const h = makeHarness();
    expect(
      must(await h.provider.pullRequests.list(repo, { state: 'all', search: 'LOGIN' })).items.map(
        (p) => p.number,
      ),
    ).toEqual([7]);
    expect(
      must(await h.provider.pullRequests.list(repo, { state: 'all', search: '  ' })).items,
    ).toHaveLength(3);
  });

  it('refuses the assignee filter (Azure has no assignees)', async () => {
    const h = makeHarness();
    const r = await h.provider.pullRequests.list(repo, { assignee: 'x' });
    expect(code(r)).toBe('Unsupported');
    expect(!r.ok && r.error.details['feature']).toBe('pullRequests.assignee');
    expect(h.http.requests).toHaveLength(0);
  });

  it('pages with an opaque cursor and asks for one extra item to know about the next page', async () => {
    const h = makeHarness();
    const first = must(await h.provider.pullRequests.list(repo, { state: 'all', perPage: 2 }));
    expect(first.items.map((p) => p.number)).toEqual([9, 8]);
    expect(first.nextCursor).toBe('skip:2');
    expect(h.azure.log.at(-1)?.query.get('$top')).toBe('3');
    const second = must(
      await h.provider.pullRequests.list(repo, {
        state: 'all',
        perPage: 2,
        cursor: first.nextCursor ?? '',
      }),
    );
    expect(second.items.map((p) => p.number)).toEqual([7]);
    expect(second.nextCursor).toBeNull();
    expect(h.azure.log.at(-1)?.query.get('$skip')).toBe('2');
  });

  it('clamps perPage to 1..100 and rejects foreign cursors', async () => {
    const h = makeHarness();
    await h.provider.pullRequests.list(repo, { perPage: 0 });
    expect(h.azure.log.at(-1)?.query.get('$top')).toBe('2');
    await h.provider.pullRequests.list(repo, { perPage: 100_000 });
    expect(h.azure.log.at(-1)?.query.get('$top')).toBe('101');
    await h.provider.pullRequests.list(repo, { perPage: Number.NaN });
    expect(h.azure.log.at(-1)?.query.get('$top')).toBe('31');
    for (const cursor of ['abc', 'skip:-1', 'skip:1e3', 'skip:9999999999', '1']) {
      expect(code(await h.provider.pullRequests.list(repo, { cursor }))).toBe('InvalidArgument');
    }
  });

  it('rejects owners that are not organization/project without a request', async () => {
    const h = makeHarness();
    expect(code(await h.provider.pullRequests.list({ ...repo, owner: 'acme' }, {}))).toBe(
      'InvalidArgument',
    );
    expect(code(await h.provider.pullRequests.list({ ...repo, owner: 'a/b/c' }, {}))).toBe(
      'InvalidArgument',
    );
    expect(h.http.requests).toHaveLength(0);
  });

  it('skips items it cannot map instead of failing the page', async () => {
    const h = makeHarness();
    h.azure.inject(
      (m, p) => m === 'GET' && p.endsWith('/pullrequests'),
      () => ({
        status: 200,
        body: JSON.stringify({ value: [{ title: 'no id' }, { pullRequestId: 3, title: 'ok' }] }),
      }),
    );
    expect(must(await h.provider.pullRequests.list(repo, {})).items.map((p) => p.number)).toEqual([
      3,
    ]);
  });

  it('reports a malformed body as ParseError', async () => {
    const h = makeHarness();
    h.azure.inject(
      (m, p) => m === 'GET' && p.endsWith('/pullrequests'),
      () => ({ status: 200, body: '<html>' }),
    );
    expect(code(await h.provider.pullRequests.list(repo, {}))).toBe('ParseError');
  });
});

describe('pullRequests.get', () => {
  it('maps the pull request with both sides', async () => {
    const h = makeHarness();
    const pr = must(await h.provider.pullRequests.get(repo, 7));
    expect(pr).toMatchObject({
      number: 7,
      state: 'open',
      head: { ref: 'feature', sha: sha(2) },
      base: { ref: 'main', sha: sha(1) },
      reviewState: 'reviewRequired',
      mergeable: true,
    });
    expect(pr.webUrl).toBe('https://dev.azure.com/acme/Web/_git/app/pullrequest/7');
  });

  it('rejects invalid numbers without a request and reports missing ones', async () => {
    const h = makeHarness();
    for (const n of [0, -3, 1.5, Number.NaN])
      expect(code(await h.provider.pullRequests.get(repo, n))).toBe('InvalidArgument');
    expect(h.http.requests).toHaveLength(0);
    expect(code(await h.provider.pullRequests.get(repo, 4040))).toBe('NotFound');
  });

  it('encodes repository names with spaces and unicode', async () => {
    const h = makeHarness();
    await h.provider.pullRequests.get(
      { host: 'dev.azure.com', owner: 'acme/Web', name: 'ünï app' },
      1,
    );
    expect(h.http.requests[0]?.url).toContain('/repositories/%C3%BCn%C3%AF%20app/pullrequests/1');
  });
});

describe('pullRequests.create', () => {
  it('creates a pull request with refs, draft flag, labels and resolved reviewers', async () => {
    const h = makeHarness();
    const pr = must(
      await h.provider.pullRequests.create(repo, {
        ...spec,
        draft: true,
        labels: ['ui', 'x'],
        reviewers: ['grace@example.com', 'Grace Hopper', '55555555-5555-4555-8555-555555555555'],
      }),
    );
    expect(pr).toMatchObject({
      title: 'New feature',
      body: 'Body ünï',
      draft: true,
      state: 'open',
    });
    const post = h.azure.log.find((l) => l.method === 'POST' && l.path.endsWith('/pullrequests'));
    expect(post?.body).toEqual({
      sourceRefName: 'refs/heads/topic',
      targetRefName: 'refs/heads/main',
      title: 'New feature',
      description: 'Body ünï',
      isDraft: true,
      reviewers: [
        { id: '66666666-6666-4666-8666-666666666666' },
        { id: '55555555-5555-4555-8555-555555555555' },
      ],
      labels: [{ name: 'ui' }, { name: 'x' }],
    });
  });

  it('does not double-prefix full ref names and omits empty optional fields', async () => {
    const h = makeHarness();
    must(
      await h.provider.pullRequests.create(repo, {
        ...spec,
        head: { branch: 'refs/heads/topic' },
        base: 'refs/heads/main',
      }),
    );
    const body = h.azure.log.find((l) => l.method === 'POST')?.body as Record<string, unknown>;
    expect(body['sourceRefName']).toBe('refs/heads/topic');
    expect(body).not.toHaveProperty('reviewers');
    expect(body).not.toHaveProperty('labels');
    expect(body).not.toHaveProperty('forkSource');
  });

  it('refuses a duplicate active pull request as alreadyExists', async () => {
    const h = makeHarness();
    must(await h.provider.pullRequests.create(repo, spec));
    const again = await h.provider.pullRequests.create(repo, spec);
    expect(code(again)).toBe('PreconditionFailed');
    expect(reason(again)).toBe('alreadyExists');
  });

  it('validates before sending anything', async () => {
    const h = makeHarness();
    expect(code(await h.provider.pullRequests.create(repo, { ...spec, title: '  ' }))).toBe(
      'InvalidArgument',
    );
    expect(code(await h.provider.pullRequests.create(repo, { ...spec, base: '' }))).toBe(
      'InvalidArgument',
    );
    expect(
      code(await h.provider.pullRequests.create(repo, { ...spec, head: { branch: ' ' } })),
    ).toBe('InvalidArgument');
    const a = await h.provider.pullRequests.create(repo, { ...spec, assignees: ['x'] });
    expect(code(a)).toBe('Unsupported');
    expect(h.http.requests).toHaveLength(0);
  });

  it('fails on an unknown reviewer without creating anything', async () => {
    const h = makeHarness();
    const r = await h.provider.pullRequests.create(repo, {
      ...spec,
      reviewers: ['grace@example.com', 'ghost@example.com'],
    });
    expect(code(r)).toBe('InvalidArgument');
    expect(!r.ok && r.error.details['login']).toBe('ghost@example.com');
    expect(h.azure.count('POST', /pullrequests$/)).toBe(0);
  });

  it('does not match reviewers by substring', async () => {
    const h = makeHarness();
    expect(
      code(await h.provider.pullRequests.create(repo, { ...spec, reviewers: ['grace'] })),
    ).toBe('InvalidArgument');
  });

  it('de-duplicates reviewers', async () => {
    const h = makeHarness();
    must(
      await h.provider.pullRequests.create(repo, {
        ...spec,
        reviewers: ['grace@example.com', 'GRACE@example.com'],
      }),
    );
    expect(
      (h.azure.log.find((l) => l.method === 'POST')?.body as { reviewers: unknown[] }).reviewers,
    ).toHaveLength(1);
  });

  it('sends the fork repository id when the head lives in a fork', async () => {
    const h = makeHarness();
    const pr = must(
      await h.provider.pullRequests.create(repo, {
        ...spec,
        head: {
          branch: 'topic',
          repo: { host: 'dev.azure.com', owner: 'acme/Web', name: 'app-fork' },
        },
      }),
    );
    const body = h.azure.log.find((l) => l.method === 'POST' && l.path.endsWith('/pullrequests'))
      ?.body as { forkSource: { repository: { id: string } } };
    expect(body.forkSource.repository.id).toBe('33333333-3333-4333-8333-333333333333');
    expect(pr.head.repo?.name).toBe('app-fork');
  });

  it('treats a head repo equal to the base (any case) as the same repository', async () => {
    const h = makeHarness();
    must(
      await h.provider.pullRequests.create(repo, {
        ...spec,
        head: {
          branch: 'topic',
          repo: { host: 'dev.azure.com', owner: 'ACME/web', name: 'APP' },
        },
      }),
    );
    expect(h.azure.log.find((l) => l.method === 'POST')?.body).not.toHaveProperty('forkSource');
  });

  it('does not repeat a creation that failed with 503', async () => {
    const h = makeHarness();
    h.azure.inject(
      (m, p) => m === 'POST' && p.endsWith('/pullrequests'),
      () => ({ status: 503, body: '{"message":"busy"}' }),
    );
    const r = await h.provider.pullRequests.create(repo, spec);
    expect(code(r)).toBe('Io');
    expect(h.azure.count('POST', /pullrequests$/)).toBe(1);
    expect(h.azure.prs).toHaveLength(3);
  });
});

describe('pullRequests.merge', () => {
  const merge = (
    h: ReturnType<typeof makeHarness>,
    method: 'merge' | 'squash' | 'rebase',
    extra = {},
  ) => h.provider.pullRequests.merge(repo, 7, { method, ...extra });

  it.each([
    ['merge', 'noFastForward'],
    ['squash', 'squash'],
    ['rebase', 'rebase'],
  ] as const)(
    'maps %s to the %s strategy and reports the merge commit',
    async (method, strategy) => {
      const h = makeHarness();
      const r = must(await merge(h, method));
      expect(r).toEqual({ merged: true, sha: sha(0xabc) });
      const patch = h.azure.log.find((l) => l.method === 'PATCH')?.body as {
        status: string;
        lastMergeSourceCommit: { commitId: string };
        completionOptions: Record<string, unknown>;
      };
      expect(patch.status).toBe('completed');
      expect(patch.lastMergeSourceCommit.commitId).toBe(sha(2));
      expect(patch.completionOptions['mergeStrategy']).toBe(strategy);
      expect(patch.completionOptions['deleteSourceBranch']).toBe(false);
      expect(patch.completionOptions).not.toHaveProperty('mergeCommitMessage');
    },
  );

  it('passes branch deletion and combines title and message', async () => {
    const h = makeHarness();
    must(await merge(h, 'squash', { deleteBranch: true, title: 'T', message: 'M' }));
    const patch = h.azure.log.find((l) => l.method === 'PATCH')?.body as {
      completionOptions: Record<string, unknown>;
    };
    expect(patch.completionOptions).toMatchObject({
      deleteSourceBranch: true,
      mergeCommitMessage: 'T\n\nM',
    });
  });

  it('uses the title alone, or the message alone, as the merge commit message', async () => {
    const a = makeHarness();
    must(await merge(a, 'merge', { title: 'Only title' }));
    expect(
      (
        a.azure.log.find((l) => l.method === 'PATCH')?.body as {
          completionOptions: Record<string, unknown>;
        }
      ).completionOptions['mergeCommitMessage'],
    ).toBe('Only title');
    const b = makeHarness();
    must(await merge(b, 'merge', { message: 'Only message' }));
    expect(
      (
        b.azure.log.find((l) => l.method === 'PATCH')?.body as {
          completionOptions: Record<string, unknown>;
        }
      ).completionOptions['mergeCommitMessage'],
    ).toBe('Only message');
  });

  it('refuses when the head moved (full or abbreviated sha), without sending the PATCH', async () => {
    const h = makeHarness();
    const r = await merge(h, 'merge', { expectedHeadSha: sha(99) });
    expect(reason(r)).toBe('headChanged');
    expect(h.azure.count('PATCH', /./)).toBe(0);
    must(await merge(h, 'merge', { expectedHeadSha: sha(2).slice(0, 12).toUpperCase() }));
  });

  it('refuses drafts and pull requests that are not open', async () => {
    const h = makeHarness();
    const draft = h.azure.prs[0];
    if (draft) draft.isDraft = true;
    expect(reason(await merge(h, 'merge'))).toBe('draft');
    expect(reason(await h.provider.pullRequests.merge(repo, 9, { method: 'merge' }))).toBe(
      'notOpen',
    );
    expect(reason(await h.provider.pullRequests.merge(repo, 8, { method: 'merge' }))).toBe(
      'notOpen',
    );
    expect(h.azure.count('PATCH', /./)).toBe(0);
  });

  it('polls while Azure completes asynchronously, with growing waits', async () => {
    const h = makeHarness();
    const pr = h.azure.prs[0];
    if (pr) pr.completionPolls = 2;
    const r = must(await merge(h, 'merge'));
    expect(r.merged).toBe(true);
    expect(h.delays()).toEqual([500, 1000]);
    expect(h.azure.count('GET', /pullrequests\/7$/)).toBe(3);
  });

  it('reports merged:false when completion is still pending after the poll budget', async () => {
    const h = makeHarness();
    const pr = h.azure.prs[0];
    if (pr) pr.completionPolls = 1000;
    expect(must(await merge(h, 'merge'))).toEqual({ merged: false, sha: null });
    expect(h.delays()).toEqual([500, 1000, 2000, 4000, 4000, 4000]);
  });

  it('reports conflicts as notMergeable with the server detail', async () => {
    const h = makeHarness();
    const pr = h.azure.prs[0];
    if (pr) pr.mergeStatus = 'conflicts';
    const r = await merge(h, 'merge');
    expect(reason(r)).toBe('notMergeable');
    expect(!r.ok && r.error.details['detail']).toBe('Merge conflicts');
  });

  it('maps a stale lastMergeSourceCommit rejection to headChanged and policy rejections to notMergeable', async () => {
    const h = makeHarness();
    const pr = h.azure.prs[0];
    if (pr) pr.sourceSha = sha(77); // changes between our GET and PATCH
    h.azure.inject(
      (m) => m === 'PATCH',
      () => ({ status: 400, body: '{"message":"TF401181: lastMergeSourceCommit does not match"}' }),
    );
    expect(reason(await merge(h, 'merge'))).toBe('headChanged');
    h.azure.inject(
      (m) => m === 'PATCH',
      () => ({ status: 409, body: '{"message":"TF402455: Required policy not satisfied"}' }),
    );
    expect(reason(await merge(h, 'merge'))).toBe('notMergeable');
  });

  it('is cancelled while waiting for completion', async () => {
    const clock = new HangingClock();
    const h = makeHarness({ clock });
    const pr = h.azure.prs[0];
    if (pr) pr.completionPolls = 5;
    const ac = new AbortController();
    const p = h.provider.pullRequests.merge(repo, 7, { method: 'merge' }, { signal: ac.signal });
    await new Promise((r) => setTimeout(r, 10));
    ac.abort();
    expect(code(await p)).toBe('Cancelled');
  });

  it('honours one deadline shared by all steps of the call', async () => {
    const clock = new FakeClock();
    const h = makeHarness({ clock });
    const pr = h.azure.prs[0];
    if (pr) pr.completionPolls = 50;
    const p = h.provider.pullRequests.merge(repo, 7, { method: 'merge' }, { timeoutMs: 1200 });
    await eventually(() => clock.pendingTimers === 2);
    await clock.advance(1300);
    const r = await p;
    expect(code(r)).toBe('Timeout');
    expect(clock.pendingTimers).toBe(0);
  });
});

describe('pullRequests.review', () => {
  const base = { body: '', comments: [] } as const;

  it('approves with vote 10 for the authenticated user', async () => {
    const h = makeHarness();
    const r = must(await h.provider.pullRequests.review(repo, 7, { ...base, event: 'approve' }));
    expect(r).toEqual({
      id: 'vote:7:55555555-5555-4555-8555-555555555555',
      state: 'approve',
      webUrl: 'https://dev.azure.com/acme/Web/_git/app/pullrequest/7',
    });
    const put = h.azure.log.find((l) => l.method === 'PUT');
    expect(put?.path).toContain('/reviewers/55555555-5555-4555-8555-555555555555');
    expect(put?.body).toEqual({ vote: 10 });
    expect(must(await h.provider.pullRequests.get(repo, 7)).reviewState).toBe('approved');
  });

  it('requests changes with vote -5 ("waiting for author")', async () => {
    const h = makeHarness();
    must(
      await h.provider.pullRequests.review(repo, 7, {
        ...base,
        event: 'requestChanges',
        body: 'Please fix',
      }),
    );
    expect(h.azure.log.find((l) => l.method === 'PUT')?.body).toEqual({ vote: -5 });
    expect(h.azure.threads.map((t) => t.content)).toEqual(['Please fix']);
    expect(must(await h.provider.pullRequests.get(repo, 7)).reviewState).toBe('changesRequested');
  });

  it('posts a comment-only review without voting', async () => {
    const h = makeHarness();
    const r = must(
      await h.provider.pullRequests.review(repo, 7, { ...base, event: 'comment', body: 'Nice' }),
    );
    expect(r.id).toMatch(/^thread:\d+$/);
    expect(r.webUrl).toContain('?discussionId=');
    expect(h.azure.count('PUT', /./)).toBe(0);
  });

  it('anchors line comments on the right or left side and renders suggestions', async () => {
    const h = makeHarness();
    must(
      await h.provider.pullRequests.review(repo, 7, {
        event: 'comment',
        body: '',
        comments: [
          { path: 'src/a.txt', line: 3, side: 'right', body: 'Rename', suggestion: 'better()' },
          { path: '/src\\b.txt', line: 1, side: 'left', body: 'Why?' },
        ],
      }),
    );
    expect(h.azure.threads[0]?.context).toEqual({
      filePath: '/src/a.txt',
      rightFileStart: { line: 3, offset: 1 },
      rightFileEnd: { line: 3, offset: 1 },
    });
    expect(h.azure.threads[0]?.content).toBe('Rename\n\nSuggested change:\n```\nbetter()\n```');
    expect(h.azure.threads[1]?.context).toMatchObject({
      filePath: '/src\\b.txt',
      leftFileStart: { line: 1 },
    });
  });

  it('rolls back the comments already posted when a later one fails', async () => {
    const h = makeHarness();
    h.azure.failThreadAt = 3;
    const r = await h.provider.pullRequests.review(repo, 7, {
      event: 'approve',
      body: 'overall',
      comments: [
        { path: 'a', line: 1, side: 'right', body: 'one' },
        { path: 'a', line: 2, side: 'right', body: 'two' },
      ],
    });
    expect(code(r)).toBe('Io');
    expect(h.azure.threads.map((t) => t.deleted)).toEqual([true, true]);
    expect(h.azure.count('PUT', /./)).toBe(0);
  });

  it('rolls back comments when the vote itself fails', async () => {
    const h = makeHarness();
    h.azure.inject(
      (m) => m === 'PUT',
      () => ({
        status: 403,
        body: '{"message":"TF401027: You need the GitPullRequestContribute permission"}',
      }),
    );
    const r = await h.provider.pullRequests.review(repo, 7, {
      event: 'approve',
      body: 'LGTM',
      comments: [],
    });
    expect(code(r)).toBe('AuthFailed');
    expect(h.azure.threads.every((t) => t.deleted)).toBe(true);
    expect(h.azure.threads).toHaveLength(1);
  });

  it('validates input before posting anything', async () => {
    const h = makeHarness();
    expect(
      code(
        await h.provider.pullRequests.review(repo, 7, {
          event: 'comment',
          body: ' ',
          comments: [],
        }),
      ),
    ).toBe('InvalidArgument');
    for (const line of [0, -1, 1.5]) {
      expect(
        code(
          await h.provider.pullRequests.review(repo, 7, {
            event: 'comment',
            body: '',
            comments: [{ path: 'a', line, side: 'right', body: 'x' }],
          }),
        ),
      ).toBe('InvalidArgument');
    }
    expect(
      code(
        await h.provider.pullRequests.review(repo, 7, {
          event: 'comment',
          body: '',
          comments: [{ path: ' ', line: 1, side: 'right', body: 'x' }],
        }),
      ),
    ).toBe('InvalidArgument');
    expect(
      code(
        await h.provider.pullRequests.review(repo, 0, { event: 'approve', body: '', comments: [] }),
      ),
    ).toBe('InvalidArgument');
    expect(h.azure.threads).toHaveLength(0);
  });

  it('needs credentials', async () => {
    const h = makeHarness();
    expect(
      code(
        await h
          .make({ token: null })
          .pullRequests.review(repo, 7, { event: 'approve', body: '', comments: [] }),
      ),
    ).toBe('AuthFailed');
  });
});

describe('pullRequests.diff', () => {
  it('assembles a unified diff from iteration changes and file contents', async () => {
    const h = makeHarness();
    const diff = must(await h.provider.pullRequests.diff(repo, 7));
    expect(diff).toBe(
      [
        'diff --git a/src/a.txt b/src/a.txt',
        '--- a/src/a.txt',
        '+++ b/src/a.txt',
        '@@ -1,3 +1,4 @@',
        ' one',
        '-two',
        '+TWO',
        ' three',
        '+four',
        'diff --git a/src/new.txt b/src/new.txt',
        'new file mode 100644',
        '--- /dev/null',
        '+++ b/src/new.txt',
        '@@ -0,0 +1 @@',
        '+fresh',
        'diff --git a/src/gone.txt b/src/gone.txt',
        'deleted file mode 100644',
        '--- a/src/gone.txt',
        '+++ /dev/null',
        '@@ -1 +0,0 @@',
        '-bye',
        'diff --git a/img.bin b/img.bin',
        'Binary files a/img.bin and b/img.bin differ',
        '',
      ].join('\n'),
    );
  });

  it('uses the last iteration and compares base commit with source commit', async () => {
    const h = makeHarness();
    must(await h.provider.pullRequests.diff(repo, 7));
    expect(h.azure.count('GET', /iterations\/2\/changes$/)).toBe(1);
    const item = h.azure.log.find((l) => l.path.endsWith('/items'));
    expect(item?.query.get('versionDescriptor.versionType')).toBe('commit');
    expect(item?.headers['accept']).toBe('application/octet-stream');
  });

  it('is empty when nothing changed', async () => {
    const h = makeHarness();
    h.azure.changes.length = 0;
    expect(must(await h.provider.pullRequests.diff(repo, 7))).toBe('');
  });

  it('handles renames using the original path for the old content', async () => {
    const h = makeHarness();
    h.azure.changes.length = 0;
    h.azure.changes.push({
      path: '/src/b.txt',
      originalPath: '/src/a.txt',
      changeType: 'edit, rename',
    });
    h.azure.files.set(`${sha(2)}:/src/b.txt`, 'one\ntwo\nthree\n');
    const diff = must(await h.provider.pullRequests.diff(repo, 7));
    expect(diff).toContain('similarity index 100%\nrename from src/a.txt\nrename to src/b.txt\n');
  });

  it('reports files above the size limit as binary instead of diffing them', async () => {
    const h = makeHarness();
    h.azure.changes.length = 0;
    h.azure.changes.push({ path: '/big.txt', changeType: 'edit' });
    h.azure.files.set(`${sha(1)}:/big.txt`, 'x'.repeat(2 * 1024 * 1024 + 1));
    h.azure.files.set(`${sha(2)}:/big.txt`, 'y'.repeat(2 * 1024 * 1024 + 1));
    expect(must(await h.provider.pullRequests.diff(repo, 7))).toBe(
      'diff --git a/big.txt b/big.txt\nBinary files a/big.txt and b/big.txt differ\n',
    );
  });

  it('refuses pull requests with too many files', async () => {
    const h = makeHarness();
    h.azure.changes.length = 0;
    for (let i = 0; i < 501; i++) h.azure.changes.push({ path: `/f${i}.txt`, changeType: 'add' });
    const r = await h.provider.pullRequests.diff(repo, 7);
    expect(reason(r)).toBe('tooLarge');
    expect(!r.ok && r.error.details['limit']).toBe(500);
    expect(h.azure.count('GET', /\/items$/)).toBe(0);
  });

  it('stops fetching contents once the total diff budget is exceeded', async () => {
    const h = makeHarness();
    h.azure.changes.length = 0;
    // 40 added files of almost 2 MiB on one line each: about 80 MiB of diff if all were fetched.
    const body = `${'z'.repeat(2 * 1024 * 1024 - 64)}\n`;
    for (let i = 0; i < 40; i++) {
      h.azure.changes.push({ path: `/big${i}.txt`, changeType: 'add' });
      h.azure.files.set(`${sha(2)}:/big${i}.txt`, body);
    }
    const r = await h.provider.pullRequests.diff(repo, 7);
    expect(reason(r)).toBe('tooLarge');
    expect(!r.ok && r.error.details['limit']).toBe(32 * 1024 * 1024);
    // About 16 files fit; the pool (4 workers) stops shortly after instead of reading all 40.
    expect(h.azure.count('GET', /\/items$/)).toBeLessThan(24);
  });

  it('follows paged change lists', async () => {
    const h = makeHarness();
    let calls = 0;
    h.azure.inject(
      (m, p) => m === 'GET' && p.endsWith('/changes'),
      () => {
        calls++;
        return {
          status: 200,
          body: JSON.stringify(
            calls === 1
              ? {
                  changeEntries: [{ item: { path: '/src/new.txt' }, changeType: 'add' }],
                  nextSkip: 1,
                }
              : {
                  changeEntries: [{ item: { path: '/src/gone.txt' }, changeType: 'delete' }],
                  nextSkip: 0,
                },
          ),
        };
      },
      false,
    );
    const diff = must(await h.provider.pullRequests.diff(repo, 7));
    expect(diff).toContain('b/src/new.txt');
    expect(diff).toContain('a/src/gone.txt');
    expect(calls).toBe(2);
  });

  it('propagates content failures and missing iterations', async () => {
    const h = makeHarness();
    h.azure.inject(
      (m, p) => m === 'GET' && p.endsWith('/items'),
      () => ({ status: 403, body: '{"message":"denied"}' }),
    );
    expect(code(await h.provider.pullRequests.diff(repo, 7))).toBe('AuthFailed');
    const e = makeHarness();
    e.azure.inject(
      (m, p) => m === 'GET' && p.endsWith('/iterations'),
      () => ({ status: 200, body: '{"value":[]}' }),
    );
    expect(code(await e.provider.pullRequests.diff(repo, 7))).toBe('NotFound');
    expect(code(await e.provider.pullRequests.diff(repo, 4040))).toBe('NotFound');
  });

  it('stops when cancelled', async () => {
    const h = makeHarness();
    const ac = new AbortController();
    h.azure.inject(
      (m, p) => m === 'GET' && p.endsWith('/iterations'),
      () => {
        ac.abort();
        return undefined;
      },
    );
    expect(code(await h.provider.pullRequests.diff(repo, 7, { signal: ac.signal }))).toBe(
      'Cancelled',
    );
  });

  it('returns Timeout when the deadline reason is an AppError timeout', async () => {
    const h = makeHarness();
    const ac = new AbortController();
    ac.abort(AppError.timeout(5));
    expect(code(await h.provider.pullRequests.diff(repo, 7, { signal: ac.signal }))).toBe(
      'Timeout',
    );
  });
});
