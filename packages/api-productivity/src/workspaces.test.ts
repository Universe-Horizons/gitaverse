/** Methods of workspaces, Launchpad and WIP over the real workspace service on an in-memory file system. */
import { afterEach, describe, expect, it } from 'vitest';

import type { LaunchpadResult, WipReport } from '@git-averse/application';
import { AppError } from '@git-averse/kernel';

import { bootUnit, codeOf, must, type UnitRig } from './__fixtures__/unit-rig.js';

let rig: UnitRig;
afterEach(async () => {
  await rig.dispose();
});

const seedRepos = (r: UnitRig, ...paths: string[]) => {
  for (const p of paths) r.fs.seed({ [`${p}/.git/HEAD`]: 'ref: refs/heads/main\n' });
};

describe('workspaces CRUD', () => {
  it('creates, lists, gets, updates, reorders and removes', async () => {
    rig = await bootUnit();
    const { client } = rig;
    const a = must(await client.call('workspaces.create', { name: 'Alpha', color: '#112233' }));
    const b = must(await client.call('workspaces.create', { name: 'Beta' }));
    expect(a).toMatchObject({ name: 'Alpha', kind: 'manual', color: '#112233', repos: [] });
    expect(b).not.toHaveProperty('color');
    expect(must(await client.call('workspaces.list', {})).workspaces.map((w) => w.name)).toEqual([
      'Alpha',
      'Beta',
    ]);
    expect(must(await client.call('workspaces.get', { id: a.id })).id).toBe(a.id);

    const u = must(
      await client.call('workspaces.update', {
        id: a.id,
        patch: { name: 'Alpha 2', color: null, favourite: true, hidden: true },
      }),
    );
    expect(u).toMatchObject({ name: 'Alpha 2', favourite: true, hidden: true });
    expect(u).not.toHaveProperty('color');

    must(await client.call('workspaces.reorder', { ids: [b.id, a.id] }));
    expect(must(await client.call('workspaces.list', {})).workspaces.map((w) => w.id)).toEqual([
      b.id,
      a.id,
    ]);
    must(await client.call('workspaces.remove', { id: a.id }));
    expect(must(await client.call('workspaces.list', {})).workspaces).toHaveLength(1);
  });

  it('refuses unknown ids, bad names and duplicates in a reorder', async () => {
    rig = await bootUnit();
    const { client } = rig;
    expect(codeOf(await client.call('workspaces.get', { id: 'nope' }))).toBe('NotFound');
    expect(codeOf(await client.call('workspaces.remove', { id: 'nope' }))).toBe('NotFound');
    expect(codeOf(await client.call('workspaces.update', { id: 'nope', patch: {} }))).toBe(
      'NotFound',
    );
    const a = must(await client.call('workspaces.create', { name: 'A' }));
    expect(codeOf(await client.call('workspaces.reorder', { ids: [a.id, a.id] }))).not.toBe('');
    expect(codeOf(await client.call('workspaces.reorder', { ids: ['ghost'] }))).not.toBe('');
  });

  it('unicode names round-trip', async () => {
    rig = await bootUnit();
    const w = must(await rig.client.call('workspaces.create', { name: 'Projekte ü 日本語 🎉' }));
    expect(must(await rig.client.call('workspaces.get', { id: w.id })).name).toBe(
      'Projekte ü 日本語 🎉',
    );
  });
});

describe('workspace repositories', () => {
  it('adds a repository, favourites it, aliases it, and removes it', async () => {
    rig = await bootUnit();
    const { client } = rig;
    seedRepos(rig, '/work/app');
    const w = must(await client.call('workspaces.create', { name: 'W' }));
    const repo = must(
      await client.call('workspaces.addRepo', { workspaceId: w.id, path: '/work/app' }),
    );
    expect(repo).toMatchObject({ path: '/work/app', name: 'app', favourite: false });

    const fav = must(
      await client.call('workspaces.setFavourite', { repoId: repo.id, favourite: true }),
    );
    expect(fav.favourite).toBe(true);
    const named = must(
      await client.call('workspaces.setAlias', { repoId: repo.id, alias: 'My App' }),
    );
    expect(named).toMatchObject({ alias: 'My App', name: 'My App' });
    const cleared = must(
      await client.call('workspaces.setAlias', { repoId: repo.id, alias: null }),
    );
    expect(cleared).not.toHaveProperty('alias');
    expect(cleared.name).toBe('app');

    const got = must(await client.call('workspaces.get', { id: w.id }));
    expect(got.repos.map((r) => r.id)).toEqual([repo.id]);
    must(await client.call('workspaces.removeRepo', { workspaceId: w.id, repoId: repo.id }));
    expect(must(await client.call('workspaces.get', { id: w.id })).repos).toEqual([]);
  });

  it('refuses a path that is not a repository and unknown records', async () => {
    rig = await bootUnit();
    const { client } = rig;
    rig.fs.seedDir('/work/plain');
    const w = must(await client.call('workspaces.create', { name: 'W' }));
    expect(
      codeOf(await client.call('workspaces.addRepo', { workspaceId: w.id, path: '/work/plain' })),
    ).not.toBe('');
    expect(
      codeOf(await client.call('workspaces.addRepo', { workspaceId: w.id, path: '/nowhere' })),
    ).not.toBe('');
    expect(
      codeOf(await client.call('workspaces.addRepo', { workspaceId: 'ghost', path: '/x' })),
    ).not.toBe('');
    expect(
      codeOf(await client.call('workspaces.setFavourite', { repoId: 'ghost', favourite: true })),
    ).toBe('NotFound');
    expect(codeOf(await client.call('workspaces.setAlias', { repoId: 'ghost', alias: 'x' }))).toBe(
      'NotFound',
    );
  });

  it('lists missing repositories and relocates a moved one', async () => {
    rig = await bootUnit();
    const { client } = rig;
    seedRepos(rig, '/work/old', '/work/new');
    const w = must(await client.call('workspaces.create', { name: 'W' }));
    const repo = must(
      await client.call('workspaces.addRepo', { workspaceId: w.id, path: '/work/old' }),
    );
    expect(must(await client.call('workspaces.missing', {})).missing).toEqual([]);

    await rig.fs.remove('/work/old', { recursive: true });
    const missing = must(await client.call('workspaces.missing', {})).missing;
    expect(missing).toHaveLength(1);
    expect(missing[0]?.repo.id).toBe(repo.id);
    expect(missing[0]?.workspaces).toEqual(['W']);
    const checked = must(await client.call('workspaces.get', { id: w.id, checkMissing: true }));
    expect(checked.repos[0]?.missing).toBe(true);

    const moved = must(
      await client.call('workspaces.relocate', { repoId: repo.id, newPath: '/work/new' }),
    );
    expect(moved.path).toBe('/work/new');
    expect(must(await client.call('workspaces.missing', {})).missing).toEqual([]);
    expect(
      codeOf(await client.call('workspaces.relocate', { repoId: repo.id, newPath: '/work/ghost' })),
    ).not.toBe('');
  });
});

describe('synced workspaces', () => {
  it('syncFolder scans, is idempotent, skips and honours limits', async () => {
    rig = await bootUnit();
    const { client } = rig;
    seedRepos(rig, '/code/a', '/code/b', '/code/group/c');
    rig.fs.seedDir('/code/plain');
    const first = must(await client.call('workspaces.syncFolder', { path: '/code' }));
    expect(first).toMatchObject({ created: true, added: 3, removed: 0, truncated: false });
    expect(first.workspace.kind).toBe('folder');
    expect(first.workspace.repos.map((r) => r.name).sort()).toEqual(['a', 'b', 'c']);

    const again = must(await client.call('workspaces.syncFolder', { path: '/code' }));
    expect(again).toMatchObject({ created: false, added: 0, removed: 0 });
    expect(again.workspace.id).toBe(first.workspace.id);

    const limited = must(
      await client.call('workspaces.syncFolder', { path: '/code', maxRepos: 1 }),
    );
    expect(limited.truncated).toBe(true);
    // A truncated scan never removes members.
    expect(limited.workspace.repos).toHaveLength(3);
    expect(codeOf(await client.call('workspaces.syncFolder', { path: 'relative/dir' }))).toBe(
      'InvalidArgument',
    );
    expect(
      codeOf(await client.call('workspaces.syncFolder', { path: '/does/not/exist' })),
    ).not.toBe('');
  });

  it('removing a member of a synced workspace excludes it until included again; adding is refused', async () => {
    rig = await bootUnit();
    const { client } = rig;
    seedRepos(rig, '/code/a', '/code/b', '/other/z');
    const sync = must(await client.call('workspaces.syncFolder', { path: '/code' }));
    const id = sync.workspace.id;
    const a = sync.workspace.repos.find((r) => r.name === 'a');
    must(await client.call('workspaces.removeRepo', { workspaceId: id, repoId: a?.id ?? '' }));
    const refreshed = must(await client.call('workspaces.refresh', { id }));
    expect(refreshed.workspace.repos.map((r) => r.name)).toEqual(['b']);
    expect(refreshed.workspace.excluded).toEqual(['/code/a']);
    const included = must(
      await client.call('workspaces.include', { workspaceId: id, path: '/code/a' }),
    );
    expect(included.workspace.repos.map((r) => r.name).sort()).toEqual(['a', 'b']);
    expect(
      codeOf(await client.call('workspaces.addRepo', { workspaceId: id, path: '/other/z' })),
    ).toBe('PreconditionFailed');
  });

  it('imports a .code-workspace file, reports what it skipped and refreshes on re-import', async () => {
    rig = await bootUnit();
    const { client } = rig;
    seedRepos(rig, '/proj/one', '/proj/two');
    rig.fs.seed({
      '/proj/my.code-workspace': `{
        // folders
        "folders": [ { "path": "one" }, { "path": "two" }, { "path": "missing" } ],
      }`,
    });
    const r = must(
      await client.call('workspaces.importCodeWorkspace', { path: '/proj/my.code-workspace' }),
    );
    expect(r.created).toBe(true);
    expect(r.workspace.kind).toBe('codeWorkspace');
    expect(r.workspace.name).toBe('my');
    expect(r.workspace.repos.map((x) => x.name).sort()).toEqual(['one', 'two']);
    expect(r.skipped.map((s) => s.path)).toContain('/proj/missing');
    const again = must(
      await client.call('workspaces.importCodeWorkspace', { path: '/proj/my.code-workspace' }),
    );
    expect(again.created).toBe(false);
    expect(again.workspace.id).toBe(r.workspace.id);
  });

  it('rejects a malformed .code-workspace file and a relative path', async () => {
    rig = await bootUnit();
    rig.fs.seed({ '/proj/bad.code-workspace': '{ not json' });
    expect(
      codeOf(
        await rig.client.call('workspaces.importCodeWorkspace', {
          path: '/proj/bad.code-workspace',
        }),
      ),
    ).toBe('ParseError');
    expect(
      codeOf(await rig.client.call('workspaces.importCodeWorkspace', { path: 'x.code-workspace' })),
    ).toBe('InvalidArgument');
  });
});

describe('workspaces.bulk', () => {
  const setup = async () => {
    rig = await bootUnit();
    seedRepos(rig, '/w/a', '/w/b', '/w/c');
    const w = must(await rig.client.call('workspaces.create', { name: 'Bulk' }));
    for (const p of ['/w/a', '/w/b', '/w/c']) {
      must(await rig.client.call('workspaces.addRepo', { workspaceId: w.id, path: p }));
    }
    return w;
  };

  it('fetches every repository, one item each, with tally and closes the sessions it opened', async () => {
    const w = await setup();
    const r = must(
      await rig.client.call('workspaces.bulk', { action: 'fetch', workspaceId: w.id }),
    );
    expect(r).toMatchObject({ action: 'fetch', workspaceId: w.id, cancelled: false });
    expect(r.items.map((i) => i.path)).toEqual(['/w/a', '/w/b', '/w/c']);
    expect(r.items.every((i) => i.status === 'ok' && i.updates === 2)).toBe(true);
    expect(r.summary).toEqual({ ok: 3, failed: 0, skipped: 0, cancelled: 0, conflicts: 0 });
    expect(rig.fetchLog).toHaveLength(3);
    expect(rig.workspaceSessions.closed).toHaveLength(3);
  });

  it('one failing repository is an item, not an error, and does not stop the others', async () => {
    const w = await setup();
    rig.failFetch.set(
      's:/w/b',
      AppError.create({
        code: 'GitFailed',
        message: { key: 'net', fallback: 'cannot reach https://u:hunter2@example.test/r.git' },
      }),
    );
    const r = must(
      await rig.client.call('workspaces.bulk', { action: 'fetch', workspaceId: w.id }),
    );
    expect(r.summary).toMatchObject({ ok: 2, failed: 1 });
    const failed = r.items.find((i) => i.status === 'failed');
    expect(failed?.path).toBe('/w/b');
    expect(failed?.error?.code).toBe('GitFailed');
    expect(JSON.stringify(r)).not.toContain('hunter2');
  });

  it('restricts to repoIds and an unopenable repository is a failed item', async () => {
    const w = await setup();
    const full = must(await rig.client.call('workspaces.get', { id: w.id }));
    const only = full.repos.filter((x) => x.name !== 'c').map((x) => x.id);
    rig.workspaceSessions.failOpen.set(
      '/w/a',
      AppError.create({ code: 'Io', message: { key: 'io', fallback: 'cannot open' } }),
    );
    const r = must(
      await rig.client.call('workspaces.bulk', {
        action: 'fetch',
        workspaceId: w.id,
        repoIds: only,
        concurrency: 1,
      }),
    );
    expect(r.items.map((i) => [i.path, i.status])).toEqual([
      ['/w/a', 'failed'],
      ['/w/b', 'ok'],
    ]);
  });

  it('opens sessions for `open` and keeps them', async () => {
    const w = await setup();
    const r = must(await rig.client.call('workspaces.bulk', { action: 'open', workspaceId: w.id }));
    expect(r.items.every((i) => i.status === 'ok' && i.sessionId !== undefined)).toBe(true);
    expect(rig.workspaceSessions.closed).toEqual([]);
  });

  it('an unknown workspace is NotFound; a host without bulk services answers Unsupported', async () => {
    rig = await bootUnit();
    expect(
      codeOf(await rig.client.call('workspaces.bulk', { action: 'fetch', workspaceId: 'ghost' })),
    ).toBe('NotFound');
    await rig.dispose();
    rig = await bootUnit({ omit: ['workspaces'] });
    expect(codeOf(await rig.client.call('workspaces.list', {}))).toBe('Unsupported');
    expect(
      codeOf(await rig.client.call('workspaces.bulk', { action: 'fetch', workspaceId: 'w' })),
    ).toBe('Unsupported');
  });

  it('cancelling the request ends the run with cancelled items or a Cancelled error', async () => {
    const w = await setup();
    const call = rig.client.call(
      'workspaces.bulk',
      { action: 'fetch', workspaceId: w.id },
      { signal: AbortSignal.abort() },
    );
    const r = await call;
    if (r.ok) expect(r.value.cancelled || r.value.summary.cancelled > 0).toBe(true);
    else expect(['Cancelled', 'Timeout']).toContain(r.error.code);
  });
});

describe('launchpad and wip', () => {
  const lp: LaunchpadResult = {
    items: [
      {
        kind: 'pr',
        id: 'pr:1',
        repoId: 'r1',
        repoPath: '/w/a',
        repoName: 'a',
        title: 'Add 🎉',
        updatedAt: 5,
        webUrl: 'https://tok:s3cr3t@example.test/a/pull/1',
        number: 1,
        state: 'open',
        draft: false,
        author: 'ada',
        headBranch: 'feat',
        baseBranch: 'main',
        reviewState: 'approved',
        mergeable: null,
        labels: ['x'],
      },
      {
        kind: 'issue',
        id: 'issue:2',
        repoId: 'r1',
        repoPath: '/w/a',
        repoName: 'a',
        title: 'Bug',
        updatedAt: null,
        webUrl: null,
        number: 2,
        key: 'A-2',
        state: 'closed',
        author: 'bob',
        labels: [],
        assignees: ['ada'],
      },
      {
        kind: 'wip',
        id: 'wip:r2',
        repoId: 'r2',
        repoPath: '/w/b',
        repoName: 'b',
        title: 'WIP on main',
        updatedAt: null,
        webUrl: null,
        wip: {
          repoId: 'r2',
          path: '/w/b',
          name: 'b',
          head: 'branch',
          branch: 'main',
          upstream: { ahead: 1, behind: 2 },
          staged: 1,
          unstaged: 2,
          untracked: 3,
          conflicted: 0,
          changed: 6,
          truncated: false,
          stashCount: 1,
          operation: 'none',
          dirty: true,
        },
      },
    ],
    skipped: [{ repoId: 'r3', path: '/w/c', source: 'pr', reason: 'notHosted' }],
    failures: [
      {
        repoId: 'r4',
        path: '/w/d',
        source: 'issue',
        error: AppError.create({
          code: 'GitFailed',
          message: { key: 'n', fallback: 'failed with Authorization: Bearer abc.def.ghi' },
        }),
      },
    ],
    counts: { pr: 1, issue: 1, wip: 1 },
    truncated: true,
  };

  it('launchpad maps all item kinds, redacts URLs and errors, and passes filters through', async () => {
    rig = await bootUnit();
    rig.launchpad.result = lp;
    const r = must(
      await rig.client.call('launchpad.items', {
        workspaceId: 'w1',
        kinds: ['pr', 'wip'],
        scope: 'mine',
        text: 'add',
        limit: 10,
        concurrency: 2,
        perPage: 20,
      }),
    );
    expect(r.items.map((i) => i.kind)).toEqual(['pr', 'issue', 'wip']);
    expect(r.counts).toEqual({ pr: 1, issue: 1, wip: 1 });
    expect(r.truncated).toBe(true);
    expect(r.skipped).toEqual([{ repoId: 'r3', path: '/w/c', source: 'pr', reason: 'notHosted' }]);
    expect(r.failures[0]?.error.code).toBe('GitFailed');
    const text = JSON.stringify(r);
    expect(text).not.toContain('s3cr3t');
    expect(text).not.toContain('abc.def.ghi');
    expect(r.items[2]).toMatchObject({
      kind: 'wip',
      wip: { upstream: { ahead: 1, behind: 2 }, dirty: true },
    });
    expect(rig.launchpad.calls[0]).toMatchObject({
      workspaceId: 'w1',
      filters: { kinds: ['pr', 'wip'], scope: 'mine', text: 'add', limit: 10 },
      options: { concurrency: 2, perPage: 20 },
    });
    expect(rig.launchpad.calls[0]?.filters).not.toHaveProperty('state');
  });

  it('service errors and a missing service', async () => {
    rig = await bootUnit();
    rig.launchpad.failure = AppError.create({
      code: 'NotFound',
      message: { key: 'x', fallback: 'no workspace' },
    });
    rig.wip.failure = AppError.create({
      code: 'NotFound',
      message: { key: 'x', fallback: 'no workspace' },
    });
    expect(codeOf(await rig.client.call('launchpad.items', { workspaceId: 'w' }))).toBe('NotFound');
    expect(codeOf(await rig.client.call('wip.repos', { workspaceId: 'w' }))).toBe('NotFound');
    await rig.dispose();
    rig = await bootUnit({ omit: ['launchpad', 'wip'] });
    expect(codeOf(await rig.client.call('launchpad.items', { workspaceId: 'w' }))).toBe(
      'Unsupported',
    );
    expect(codeOf(await rig.client.call('wip.repos', { workspaceId: 'w' }))).toBe('Unsupported');
  });

  it('wip maps the report and passes options through', async () => {
    rig = await bootUnit();
    const report: WipReport = {
      repos: [
        {
          repoId: 'r2',
          path: '/w/b',
          name: 'b',
          head: 'detached',
          branch: null,
          staged: 0,
          unstaged: 1,
          untracked: 0,
          conflicted: 1,
          changed: 1,
          truncated: true,
          stashCount: 0,
          operation: 'rebase',
          dirty: true,
        },
      ],
      skipped: [{ repoId: 'r5', path: '/w/e', reason: 'missing' }],
      failures: [
        {
          repoId: 'r6',
          path: '/w/f',
          error: AppError.create({ code: 'Io', message: { key: 'i', fallback: 'broken' } }),
        },
      ],
      examined: 3,
    };
    rig.wip.report = report;
    const r = must(
      await rig.client.call('wip.repos', {
        workspaceId: 'w1',
        includeClean: true,
        repoIds: ['r2'],
        concurrency: 4,
      }),
    );
    expect(r.examined).toBe(3);
    expect(r.repos[0]).toMatchObject({
      head: 'detached',
      branch: null,
      operation: 'rebase',
      truncated: true,
    });
    expect(r.repos[0]).not.toHaveProperty('upstream');
    expect(r.skipped).toEqual([{ repoId: 'r5', path: '/w/e', reason: 'missing' }]);
    expect(r.failures[0]?.error.code).toBe('Io');
    expect(rig.wip.calls[0]).toMatchObject({
      workspaceId: 'w1',
      options: { includeClean: true, repoIds: ['r2'], concurrency: 4 },
    });
  });
});
