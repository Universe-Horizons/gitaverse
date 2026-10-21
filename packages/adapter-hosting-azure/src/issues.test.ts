import * as fc from 'fast-check';
import { describe, expect, it } from 'vitest';

import { makeHarness, must, repo } from './__fixtures__/harness.js';
import { buildWiql, wiqlString } from './issues.js';

const code = (r: { ok: boolean; error?: { code: string } }): string =>
  r.ok ? 'ok' : (r.error?.code ?? '?');
const reason = (r: { ok: boolean; error?: { details: Record<string, unknown> } }): unknown =>
  r.ok ? undefined : r.error?.details['reason'];

describe('wiql', () => {
  it('quotes string literals by doubling single quotes', () => {
    expect(wiqlString("O'Brien")).toBe("'O''Brien'");
    expect(wiqlString("'; DROP --")).toBe("'''; DROP --'");
  });

  it('builds the open, closed and all queries', () => {
    expect(buildWiql({})).toBe(
      "SELECT [System.Id] FROM WorkItems WHERE [System.TeamProject] = @project AND [System.StateCategory] IN ('Proposed', 'InProgress') ORDER BY [System.ChangedDate] DESC",
    );
    expect(buildWiql({ state: 'closed' })).toContain("IN ('Resolved', 'Completed', 'Removed')");
    expect(buildWiql({ state: 'all' })).not.toContain('StateCategory');
  });

  it('adds assignee, author, labels and search as quoted literals, @Me unquoted', () => {
    const q = buildWiql({
      state: 'all',
      assignee: "O'Brien",
      author: '@ME',
      labels: ['a', "b'c"],
      search: ' crash ',
    });
    expect(q).toContain("[System.AssignedTo] = 'O''Brien'");
    expect(q).toContain('[System.CreatedBy] = @Me');
    expect(q).toContain("[System.Tags] CONTAINS 'a' AND [System.Tags] CONTAINS 'b''c'");
    expect(q).toContain("[System.Title] CONTAINS 'crash'");
    expect(buildWiql({ search: '   ' })).not.toContain('Title');
  });

  it('keeps every user value inside a string literal (property)', () => {
    fc.assert(
      fc.property(fc.string(), (s) => {
        const q = buildWiql({ state: 'all', assignee: s, search: `${s}x`, labels: [s] });
        // Removing all well-formed literals must leave no stray user text behind.
        const stripped = q.replace(/'(?:[^']|'')*'/g, "''");
        expect(stripped).toBe(
          "SELECT [System.Id] FROM WorkItems WHERE [System.TeamProject] = @project AND [System.AssignedTo] = '' AND [System.Tags] CONTAINS '' AND [System.Title] CONTAINS '' ORDER BY [System.ChangedDate] DESC",
        );
      }),
    );
  });
});

describe('issues.list', () => {
  it('lists open issues of the project only, newest change first, in WIQL order', async () => {
    const h = makeHarness();
    const page = must(await h.provider.issues.list(repo, {}));
    expect(page.items.map((i) => i.number)).toEqual([12]);
    expect(page.items[0]).toMatchObject({
      key: '#12',
      title: 'Crash on start',
      state: 'open',
      body: 'It crashes\nalways & ever',
      labels: ['bug', 'urgent'],
    });
    expect(page.items[0]?.webUrl).toBe('https://dev.azure.com/acme/Web/_workitems/edit/12');
    expect(h.azure.log[0]?.path).toBe('/acme/Web/_apis/wit/wiql');
  });

  it('supports closed and all', async () => {
    const h = makeHarness();
    expect(
      must(await h.provider.issues.list(repo, { state: 'closed' })).items.map((i) => i.number),
    ).toEqual([13]);
    expect(
      must(await h.provider.issues.list(repo, { state: 'all' }))
        .items.map((i) => i.number)
        .sort(),
    ).toEqual([12, 13]);
  });

  it('filters by assignee, labels and title text', async () => {
    const h = makeHarness();
    expect(
      must(await h.provider.issues.list(repo, { assignee: 'grace@example.com' })).items,
    ).toHaveLength(1);
    expect(must(await h.provider.issues.list(repo, { assignee: 'nobody' })).items).toHaveLength(0);
    expect(
      must(await h.provider.issues.list(repo, { labels: ['bug', 'urgent'] })).items,
    ).toHaveLength(1);
    expect(
      must(await h.provider.issues.list(repo, { labels: ['bug', 'other'] })).items,
    ).toHaveLength(0);
    expect(must(await h.provider.issues.list(repo, { search: 'crash' })).items).toHaveLength(1);
    expect(must(await h.provider.issues.list(repo, { search: "it's" })).items).toHaveLength(0);
  });

  it('pages over the WIQL result, fetching details only for the page', async () => {
    const h = makeHarness();
    for (let i = 0; i < 25; i++)
      h.azure.workItems.push(
        h.azure.makeItem(600 + i, 'Issue', {
          'System.Title': `Item ${i}`,
          'System.State': 'To Do',
          'System.StateCategory': 'Proposed',
        }),
      );
    const first = must(await h.provider.issues.list(repo, { perPage: 10 }));
    expect(first.items).toHaveLength(10);
    expect(first.nextCursor).toBe('skip:10');
    expect(h.azure.log.find((l) => l.path.endsWith('/wiql'))?.query.get('$top')).toBe('11');
    const batch = h.azure.log.find((l) => l.path.endsWith('/workitemsbatch'))?.body as {
      ids: number[];
    };
    expect(batch.ids).toHaveLength(10);
    const second = must(
      await h.provider.issues.list(repo, { perPage: 10, cursor: first.nextCursor ?? '' }),
    );
    const third = must(
      await h.provider.issues.list(repo, { perPage: 10, cursor: second.nextCursor ?? '' }),
    );
    expect(third.nextCursor).toBeNull();
    const all = [...first.items, ...second.items, ...third.items].map((i) => i.number);
    expect(new Set(all).size).toBe(all.length);
    expect(all).toHaveLength(26);
  });

  it('keeps the WIQL order even if the batch API returns another one, and drops vanished items', async () => {
    const h = makeHarness();
    h.azure.inject(
      (m, p) => m === 'POST' && p.endsWith('/wiql'),
      () => ({
        status: 200,
        body: JSON.stringify({ workItems: [{ id: 13 }, { id: 12 }, { id: 999 }] }),
      }),
    );
    expect(
      must(await h.provider.issues.list(repo, { state: 'all' })).items.map((i) => i.number),
    ).toEqual([13, 12]);
  });

  it('batches in chunks of 200', async () => {
    const h = makeHarness();
    h.azure.inject(
      (m, p) => m === 'POST' && p.endsWith('/wiql'),
      () => ({
        status: 200,
        body: JSON.stringify({ workItems: Array.from({ length: 100 }, (_, i) => ({ id: i + 1 })) }),
      }),
    );
    must(await h.provider.issues.list(repo, { perPage: 100 }));
    expect(h.azure.count('POST', /workitemsbatch$/)).toBe(1);
  });

  it('validates the cursor and the owner', async () => {
    const h = makeHarness();
    expect(code(await h.provider.issues.list(repo, { cursor: 'x' }))).toBe('InvalidArgument');
    expect(code(await h.provider.issues.list({ ...repo, owner: 'acme' }, {}))).toBe(
      'InvalidArgument',
    );
  });

  it('does not repeat a failed query body twice more than the retry budget', async () => {
    const h = makeHarness();
    h.azure.inject(
      (m, p) => m === 'POST' && p.endsWith('/wiql'),
      () => ({ status: 503, body: '{}' }),
    );
    must(await h.provider.issues.list(repo, {})); // the read-only POST is retried and then succeeds
    expect(h.azure.count('POST', /wiql$/)).toBe(2);
  });
});

describe('issues.get', () => {
  it('maps a work item', async () => {
    const h = makeHarness();
    const issue = must(await h.provider.issues.get(repo, 12));
    expect(issue).toMatchObject({
      number: 12,
      state: 'open',
      author: { login: 'ada@example.com' },
      assignees: [{ login: 'grace@example.com' }],
    });
    expect(issue.createdAt).toBeGreaterThan(0);
  });

  it('hides work items of other projects and unknown ones', async () => {
    const h = makeHarness();
    expect(code(await h.provider.issues.get(repo, 14))).toBe('NotFound');
    expect(code(await h.provider.issues.get(repo, 999_999))).toBe('NotFound');
    for (const n of [0, -1, 1.2])
      expect(code(await h.provider.issues.get(repo, n))).toBe('InvalidArgument');
  });
});

describe('issues.create', () => {
  const spec = {
    title: 'New bug',
    body: 'Line 1\nLine <2>',
    labels: ['bug', 'p1'],
    assignees: ['grace@example.com'],
  };

  it('creates a work item of the discovered type with JSON Patch', async () => {
    const h = makeHarness();
    const issue = must(await h.provider.issues.create(repo, spec));
    expect(issue).toMatchObject({
      title: 'New bug',
      body: 'Line 1\nLine <2>',
      labels: ['bug', 'p1'],
      state: 'open',
    });
    const post = h.azure.log.find((l) => l.method === 'POST' && l.path.includes('/workitems/'));
    expect(post?.path).toBe('/acme/Web/_apis/wit/workitems/$Issue');
    expect(post?.headers['content-type']).toBe('application/json-patch+json');
    expect(post?.body).toEqual([
      { op: 'add', path: '/fields/System.Title', value: 'New bug' },
      {
        op: 'add',
        path: '/fields/System.Description',
        value: '<div>Line 1<br>Line &lt;2&gt;</div>',
      },
      { op: 'add', path: '/fields/System.Tags', value: 'bug; p1' },
      { op: 'add', path: '/fields/System.AssignedTo', value: 'grace@example.com' },
    ]);
  });

  it('omits empty optional fields and caches the discovered type', async () => {
    const h = makeHarness();
    must(await h.provider.issues.create(repo, { title: 'A', body: '', labels: [], assignees: [] }));
    must(await h.provider.issues.create(repo, { title: 'B', body: '', labels: [], assignees: [] }));
    const post = h.azure.log.find((l) => l.method === 'POST' && l.path.includes('/workitems/'));
    expect(post?.body).toEqual([{ op: 'add', path: '/fields/System.Title', value: 'A' }]);
    expect(h.azure.count('GET', /workitemtypes$/)).toBe(1);
  });

  it('prefers the first known type and fails when none fits', async () => {
    const h = makeHarness();
    h.azure.inject(
      (_m, p) => p.endsWith('/workitemtypes'),
      () => ({
        status: 200,
        body: JSON.stringify({
          value: [{ name: 'Task' }, { name: 'User Story' }, { name: 'Issue' }],
        }),
      }),
    );
    must(await h.provider.issues.create(repo, { title: 'A', body: '', labels: [], assignees: [] }));
    expect(
      h.azure.log.find((l) => l.method === 'POST' && l.path.includes('/workitems/'))?.path,
    ).toContain('$Issue');
    const none = makeHarness();
    none.azure.inject(
      (_m, p) => p.endsWith('/workitemtypes'),
      () => ({ status: 200, body: JSON.stringify({ value: [{ name: 'Epic' }] }) }),
    );
    expect(
      reason(
        await none.provider.issues.create(repo, {
          title: 'A',
          body: '',
          labels: [],
          assignees: [],
        }),
      ),
    ).toBe('noIssueType');
    const scrum = makeHarness();
    scrum.azure.inject(
      (_m, p) => p.endsWith('/workitemtypes'),
      () => ({ status: 200, body: JSON.stringify({ value: [{ name: 'Product Backlog Item' }] }) }),
    );
    must(
      await scrum.provider.issues.create(repo, { title: 'A', body: '', labels: [], assignees: [] }),
    );
    expect(
      scrum.azure.log.find((l) => l.method === 'POST' && l.path.includes('/workitems/'))?.path,
    ).toContain('Product Backlog Item');
  });

  it('validates the title, assignees and owner without sending anything', async () => {
    const h = makeHarness();
    expect(code(await h.provider.issues.create(repo, { ...spec, title: '   ' }))).toBe(
      'InvalidArgument',
    );
    expect(code(await h.provider.issues.create(repo, { ...spec, title: 'x'.repeat(256) }))).toBe(
      'InvalidArgument',
    );
    expect(code(await h.provider.issues.create(repo, { ...spec, assignees: ['a', 'b'] }))).toBe(
      'InvalidArgument',
    );
    expect(code(await h.provider.issues.create({ ...repo, owner: 'x' }, spec))).toBe(
      'InvalidArgument',
    );
    expect(h.http.requests).toHaveLength(0);
  });

  it('trims the title and keeps unicode', async () => {
    const h = makeHarness();
    const issue = must(
      await h.provider.issues.create(repo, {
        title: '  Ünïcode 日本  ',
        body: '',
        labels: [],
        assignees: [],
      }),
    );
    expect(issue.title).toBe('Ünïcode 日本');
  });

  it('does not repeat a creation on 503', async () => {
    const h = makeHarness();
    h.azure.inject(
      (m, p) => m === 'POST' && p.includes('/workitems/'),
      () => ({ status: 503, body: '{}' }),
    );
    expect(code(await h.provider.issues.create(repo, spec))).toBe('Io');
    expect(h.azure.count('POST', /workitems\//)).toBe(1);
  });
});

describe('issues.update', () => {
  const patchOps = (h: ReturnType<typeof makeHarness>) =>
    h.azure.log.find((l) => l.method === 'PATCH')?.body;

  it('changes title, body, labels and assignee', async () => {
    const h = makeHarness();
    const issue = must(
      await h.provider.issues.update(repo, 12, {
        title: ' New title ',
        body: 'x\ny',
        labels: ['a', 'b'],
        assignees: ['ada@example.com'],
      }),
    );
    expect(issue).toMatchObject({
      title: 'New title',
      body: 'x\ny',
      labels: ['a', 'b'],
      assignees: [{ login: 'ada@example.com' }],
    });
    expect(patchOps(h)).toEqual([
      { op: 'add', path: '/fields/System.Title', value: 'New title' },
      { op: 'add', path: '/fields/System.Description', value: '<div>x<br>y</div>' },
      { op: 'add', path: '/fields/System.Tags', value: 'a; b' },
      { op: 'add', path: '/fields/System.AssignedTo', value: 'ada@example.com' },
    ]);
  });

  it('clears labels and the assignee with empty lists', async () => {
    const h = makeHarness();
    const issue = must(await h.provider.issues.update(repo, 12, { labels: [], assignees: [] }));
    expect(issue.labels).toEqual([]);
    expect(issue.assignees).toEqual([]);
  });

  it('closes by the Completed state category and reopens by Proposed', async () => {
    const h = makeHarness();
    expect(must(await h.provider.issues.update(repo, 12, { state: 'closed' })).state).toBe(
      'closed',
    );
    expect(patchOps(h)).toEqual([{ op: 'add', path: '/fields/System.State', value: 'Done' }]);
    expect(must(await h.provider.issues.update(repo, 12, { state: 'open' })).state).toBe('open');
    expect(h.azure.log.filter((l) => l.method === 'PATCH').at(-1)?.body).toEqual([
      { op: 'add', path: '/fields/System.State', value: 'To Do' },
    ]);
  });

  it('does not touch the state when it already matches, and sends nothing for an empty patch', async () => {
    const h = makeHarness();
    must(await h.provider.issues.update(repo, 12, { state: 'open' }));
    must(await h.provider.issues.update(repo, 12, {}));
    expect(h.azure.count('PATCH', /./)).toBe(0);
    expect(h.azure.count('GET', /workitemtypes\/.*\/states$/)).toBe(0);
  });

  it('fails clearly when the type has no suitable state', async () => {
    const h = makeHarness();
    h.azure.inject(
      (_m, p) => p.endsWith('/states'),
      () => ({
        status: 200,
        body: JSON.stringify({ value: [{ name: 'Weird', category: 'InProgress' }] }),
      }),
    );
    expect(reason(await h.provider.issues.update(repo, 12, { state: 'closed' }))).toBe('noState');
    expect(h.azure.count('PATCH', /./)).toBe(0);
  });

  it('validates input and reports missing or foreign work items', async () => {
    const h = makeHarness();
    expect(code(await h.provider.issues.update(repo, 12, { title: '  ' }))).toBe('InvalidArgument');
    expect(code(await h.provider.issues.update(repo, 12, { title: 'x'.repeat(256) }))).toBe(
      'InvalidArgument',
    );
    expect(code(await h.provider.issues.update(repo, 12, { assignees: ['a', 'b'] }))).toBe(
      'InvalidArgument',
    );
    expect(code(await h.provider.issues.update(repo, 0, {}))).toBe('InvalidArgument');
    expect(code(await h.provider.issues.update(repo, 14, { title: 'x' }))).toBe('NotFound');
    expect(code(await h.provider.issues.update(repo, 888, { title: 'x' }))).toBe('NotFound');
    expect(h.azure.count('PATCH', /./)).toBe(0);
  });

  it('propagates server rule violations as InvalidArgument', async () => {
    const h = makeHarness();
    h.azure.inject(
      (m) => m === 'PATCH',
      () => ({ status: 400, body: '{"message":"TF401320: Rule Error for field State."}' }),
    );
    expect(code(await h.provider.issues.update(repo, 12, { title: 'x' }))).toBe('InvalidArgument');
  });
});
