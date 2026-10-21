import { describe, expect, it } from 'vitest';

import { AppError } from '@git-averse/kernel';

import { errorCode, harness, seedRepos, settle, value } from './__fixtures__/fakes.js';
import { workspacesDocumentName } from './model.js';
import { WorkspaceService } from './workspace-service.js';

async function ready(extra = {}) {
  const h = harness(extra);
  value(await h.service.load());
  return h;
}

describe('WorkspaceService: manual workspaces', () => {
  it('creates, lists, updates, orders and removes', async () => {
    const h = await ready();
    const changes: string[] = [];
    h.service.events.on('workspaces.changed', (e) => changes.push(e.reason));
    const a = value(await h.service.create({ name: ' Work ', color: '#aabbcc' }));
    const b = value(await h.service.create({ name: 'Home' }));
    expect(a).toMatchObject({
      id: 'work',
      name: 'Work',
      kind: 'manual',
      color: '#aabbcc',
      order: 0,
      repos: [],
    });
    expect(b.order).toBe(1);
    value(await h.service.reorder(['home', 'work']));
    expect(value(await h.service.list()).map((w) => w.id)).toEqual(['home', 'work']);
    const u = value(
      await h.service.update('work', { name: 'Job', hidden: true, favourite: true, color: null }),
    );
    expect(u).toMatchObject({ name: 'Job', hidden: true, favourite: true });
    expect(u.color).toBeUndefined();
    value(await h.service.remove('home'));
    expect(value(await h.service.list())).toHaveLength(1);
    expect(changes).toEqual(['created', 'created', 'reordered', 'updated', 'removed']);
  });
  it('validates names, colours and uniqueness', async () => {
    const h = await ready();
    value(await h.service.create({ name: 'Work' }));
    expect(errorCode(await h.service.create({ name: '  ' }))).toBe('InvalidArgument');
    expect(errorCode(await h.service.create({ name: 'a\nb' }))).toBe('InvalidArgument');
    expect(errorCode(await h.service.create({ name: 'x'.repeat(129) }))).toBe('InvalidArgument');
    expect(errorCode(await h.service.create({ name: 'x', color: 'red' }))).toBe('InvalidArgument');
    expect(errorCode(await h.service.create({ name: 'WORK' }))).toBe('PreconditionFailed');
    value(await h.service.create({ name: 'Other' }));
    expect(errorCode(await h.service.update('other', { name: 'work' }))).toBe('PreconditionFailed');
    expect(errorCode(await h.service.update('nope', { hidden: true }))).toBe('NotFound');
    expect(errorCode(await h.service.remove('nope'))).toBe('NotFound');
    expect(errorCode(await h.service.get('nope'))).toBe('NotFound');
    expect(errorCode(await h.service.reorder(['work']))).toBe('InvalidArgument');
    expect(errorCode(await h.service.reorder(['work', 'work']))).toBe('InvalidArgument');
  });
  it('adds and removes repositories idempotently', async () => {
    const h = await ready();
    seedRepos(h.fs, '/p/app', '/p/lib');
    h.fs.seedDir('/p/plain');
    value(await h.service.create({ name: 'W' }));
    const r = value(await h.service.addRepo('w', '/p/app/'));
    expect(r).toMatchObject({ id: 'app', path: '/p/app', name: 'app', favourite: false });
    expect(value(await h.service.addRepo('w', '/p/app')).id).toBe('app');
    value(await h.service.addRepo('w', '/p/lib'));
    expect(value(await h.service.get('w')).repos.map((x) => x.id)).toEqual(['app', 'lib']);
    expect(errorCode(await h.service.addRepo('w', 'rel'))).toBe('InvalidArgument');
    expect(errorCode(await h.service.addRepo('w', '/p/gone'))).toBe('NotFound');
    expect(errorCode(await h.service.addRepo('w', '/p/plain'))).toBe('NotARepository');
    expect(errorCode(await h.service.addRepo('zz', '/p/app'))).toBe('NotFound');
    value(await h.service.removeRepo('w', 'app'));
    expect(errorCode(await h.service.removeRepo('w', 'app'))).toBe('NotFound');
    expect(value(await h.service.get('w')).repos.map((x) => x.id)).toEqual(['lib']);
  });
  it('shares repository records between workspaces and drops unused ones', async () => {
    const h = await ready();
    seedRepos(h.fs, '/p/app');
    value(await h.service.create({ name: 'A' }));
    value(await h.service.create({ name: 'B' }));
    value(await h.service.addRepo('a', '/p/app'));
    value(await h.service.addRepo('b', '/p/app'));
    value(await h.service.remove('a'));
    expect(value(await h.service.get('b')).repos).toHaveLength(1);
    value(await h.service.removeRepo('b', 'app'));
    const stored = value(await h.store.read(workspacesDocumentName)) as {
      doc: { repos: unknown[] };
    };
    expect(stored.doc.repos).toHaveLength(0);
  });
  it('keeps favourite repositories and sets aliases', async () => {
    const h = await ready();
    seedRepos(h.fs, '/p/app');
    value(await h.service.create({ name: 'A' }));
    value(await h.service.addRepo('a', '/p/app'));
    expect(value(await h.service.setFavourite('app', true)).favourite).toBe(true);
    expect(value(await h.service.setAlias('app', 'My App')).name).toBe('My App');
    expect(value(await h.service.setAlias('app', null)).name).toBe('app');
    expect(errorCode(await h.service.setAlias('app', ''))).toBe('InvalidArgument');
    expect(errorCode(await h.service.setFavourite('zz', true))).toBe('NotFound');
    value(await h.service.removeRepo('a', 'app'));
    expect(value(await h.service.setFavourite('app', false)).id).toBe('app');
  });
});

describe('WorkspaceService: synced workspaces', () => {
  it('syncs a folder, picks up changes and honours manual removals', async () => {
    const h = await ready();
    seedRepos(h.fs, '/code/a', '/code/b');
    const first = value(await h.service.syncFolder('/code/'));
    expect(first).toMatchObject({ created: true, added: 2, removed: 0, truncated: false });
    expect(first.workspace).toMatchObject({ name: 'code', kind: 'folder', source: '/code' });
    seedRepos(h.fs, '/code/c');
    await h.fs.remove('/code/a', { recursive: true });
    const second = value(await h.service.syncFolder('/code'));
    expect(second).toMatchObject({ created: false, added: 1, removed: 1 });
    value(await h.service.removeRepo('code', 'b'));
    const third = value(await h.service.refresh('code'));
    expect(third.workspace.repos.map((r) => r.id)).toEqual(['c']);
    expect(third.skipped).toEqual([{ path: '/code/b', reason: 'excluded' }]);
    const back = value(await h.service.include('code', '/code/b'));
    expect(back.workspace.repos.map((r) => r.id).sort()).toEqual(['b', 'c']);
  });
  it('never removes members after a truncated scan', async () => {
    const h = await ready();
    seedRepos(h.fs, '/code/a', '/code/b', '/code/c');
    value(await h.service.syncFolder('/code'));
    value(await h.service.setAlias('c', 'Charlie'));
    const partial = value(await h.service.syncFolder('/code', { maxRepos: 1 }));
    expect(partial).toMatchObject({ truncated: true, removed: 0, added: 0 });
    expect(partial.workspace.repos.map((r) => r.id)).toEqual(['a', 'b', 'c']);
    expect(partial.workspace.repos[2]?.alias).toBe('Charlie');
    const full = value(await h.service.syncFolder('/code'));
    expect(full).toMatchObject({ truncated: false, removed: 0 });
  });
  it('refuses manual edits of synced workspaces', async () => {
    const h = await ready();
    seedRepos(h.fs, '/code/a', '/x/y');
    value(await h.service.syncFolder('/code'));
    const r = await h.service.addRepo('code', '/x/y');
    expect(errorCode(r)).toBe('PreconditionFailed');
    expect(!r.ok && r.error.details['reason']).toBe('syncedWorkspace');
  });
  it('errors on bad folders and manual refresh', async () => {
    const h = await ready();
    value(await h.service.create({ name: 'M' }));
    expect(errorCode(await h.service.syncFolder('rel'))).toBe('InvalidArgument');
    expect(errorCode(await h.service.syncFolder('/nope'))).toBe('NotFound');
    expect(errorCode(await h.service.refresh('m'))).toBe('PreconditionFailed');
    expect(errorCode(await h.service.refresh('zz'))).toBe('NotFound');
  });
  it('imports a .code-workspace file, mapping sub-folders to their repository', async () => {
    const h = await ready();
    seedRepos(h.fs, '/w/a', '/w/b');
    h.fs.seedDir('/w/a/pkg');
    h.fs.seedDir('/w/plain');
    h.fs.seed({
      '/w/team.code-workspace':
        '{ // x\n "folders": [{"path":"a","name":"Alpha"},{"path":"a/pkg"},{"path":"b"},{"path":"plain"},{"path":"gone"},{"uri":"vscode-remote://x/y"}],}',
    });
    const r = value(await h.service.importCodeWorkspace('/w/team.code-workspace'));
    expect(r.workspace).toMatchObject({
      name: 'team',
      kind: 'codeWorkspace',
      source: '/w/team.code-workspace',
    });
    expect(r.workspace.repos.map((x) => [x.id, x.name])).toEqual([
      ['a', 'Alpha'],
      ['b', 'b'],
    ]);
    expect(r.skipped.map((s) => s.reason).sort()).toEqual([
      'duplicate',
      'missing',
      'notARepository',
      'remote',
    ]);
    // Importing again refreshes the same workspace.
    h.fs.seed({ '/w/team.code-workspace': '{"folders":[{"path":"b"}]}' });
    const again = value(await h.service.importCodeWorkspace('/w/team.code-workspace'));
    expect(again).toMatchObject({ created: false, added: 0, removed: 1 });
    expect(value(await h.service.list())).toHaveLength(1);
    expect(value(await h.service.refresh('team')).workspace.repos).toHaveLength(1);
  });
  it('rejects bad workspace files', async () => {
    const h = await ready();
    h.fs.seed({ '/w/bad.code-workspace': '{oops' });
    h.fs.seedDir('/w/dir');
    expect(errorCode(await h.service.importCodeWorkspace('/w/bad.code-workspace'))).toBe(
      'ParseError',
    );
    expect(errorCode(await h.service.importCodeWorkspace('/w/none.code-workspace'))).toBe(
      'NotFound',
    );
    expect(errorCode(await h.service.importCodeWorkspace('/w/dir'))).toBe('InvalidArgument');
    expect(errorCode(await h.service.importCodeWorkspace('rel'))).toBe('InvalidArgument');
  });
  it('aborts an import', async () => {
    const h = await ready();
    seedRepos(h.fs, '/w/a');
    h.fs.seed({ '/w/t.code-workspace': '{"folders":[{"path":"a"}]}' });
    const c = new AbortController();
    c.abort();
    expect(
      errorCode(await h.service.importCodeWorkspace('/w/t.code-workspace', { signal: c.signal })),
    ).toBe('Cancelled');
  });
});

describe('WorkspaceService: relocate and missing repositories', () => {
  it('detects missing folders and relocates for every workspace', async () => {
    const h = await ready();
    seedRepos(h.fs, '/p/app', '/q/moved');
    value(await h.service.create({ name: 'A' }));
    value(await h.service.create({ name: 'B' }));
    value(await h.service.addRepo('a', '/p/app'));
    value(await h.service.addRepo('b', '/p/app'));
    expect(value(await h.service.list({ checkMissing: true }))[0]?.repos[0]?.missing).toBe(false);
    await h.fs.remove('/p/app', { recursive: true });
    const missing = value(await h.service.missingRepos());
    expect(missing).toHaveLength(1);
    expect([...(missing[0]?.workspaces ?? [])].sort()).toEqual(['A', 'B']);
    expect(value(await h.service.get('a', { checkMissing: true })).repos[0]?.missing).toBe(true);
    const r = value(await h.service.relocate('app', '/q/moved'));
    expect(r.path).toBe('/q/moved');
    expect(value(await h.service.get('b')).repos[0]?.path).toBe('/q/moved');
    expect(value(await h.service.missingRepos())).toEqual([]);
  });
  it('validates relocation targets', async () => {
    const h = await ready();
    seedRepos(h.fs, '/p/a', '/p/b');
    h.fs.seedDir('/p/plain');
    value(await h.service.create({ name: 'W' }));
    value(await h.service.addRepo('w', '/p/a'));
    value(await h.service.addRepo('w', '/p/b'));
    expect(errorCode(await h.service.relocate('zz', '/p/a'))).toBe('NotFound');
    expect(errorCode(await h.service.relocate('a', 'rel'))).toBe('InvalidArgument');
    expect(errorCode(await h.service.relocate('a', '/p/gone'))).toBe('NotFound');
    expect(errorCode(await h.service.relocate('a', '/p/plain'))).toBe('NotARepository');
    expect(errorCode(await h.service.relocate('a', '/p/b'))).toBe('PreconditionFailed');
    expect(value(await h.service.relocate('a', '/p/a')).path).toBe('/p/a');
  });
  it('treats unreadable folders as not missing and aborts the check', async () => {
    const h = await ready();
    seedRepos(h.fs, '/p/a');
    value(await h.service.create({ name: 'W' }));
    value(await h.service.addRepo('w', '/p/a'));
    h.fs.failNext('stat', { code: 'Io', message: 'denied' } as never);
    expect(value(await h.service.list({ checkMissing: true }))[0]?.repos[0]?.missing).toBe(false);
    const c = new AbortController();
    c.abort();
    expect(errorCode(await h.service.list({ checkMissing: true, signal: c.signal }))).toBe(
      'Cancelled',
    );
  });
});

describe('WorkspaceService: persistence', () => {
  it('survives a restart', async () => {
    const h = await ready();
    value(await h.service.create({ name: 'Keep' }));
    const again = new WorkspaceService({
      store: h.store,
      clock: h.clock,
      logger: h.logger,
      fs: h.fs,
    });
    value(await again.load());
    expect(value(await again.list()).map((w) => w.name)).toEqual(['Keep']);
    again.dispose();
  });
  it('reloads on external changes and emits an event', async () => {
    const h = await ready();
    const other = new WorkspaceService({
      store: h.store,
      clock: h.clock,
      logger: h.logger,
      fs: h.fs,
    });
    value(await other.load());
    const reasons: string[] = [];
    h.service.events.on('workspaces.changed', (e) => reasons.push(e.reason));
    value(await other.create({ name: 'FromOther' }));
    await settle();
    expect(reasons).toContain('reloaded');
    expect(value(await h.service.list()).map((w) => w.name)).toEqual(['FromOther']);
    // Both can keep writing: stale writes retry on the fresh version.
    value(await h.service.create({ name: 'Mine' }));
    value(await other.create({ name: 'Theirs' }));
    expect(value(await other.list())).toHaveLength(3);
    other.dispose();
  });
  it('quarantines a corrupt document and reports ParseError on load', async () => {
    const h = harness();
    value(
      await h.store.write(
        workspacesDocumentName,
        {
          schemaVersion: 1,
          repos: [],
          workspaces: [
            {
              id: 'x',
              name: 'x',
              kind: 'manual',
              hidden: false,
              favourite: false,
              order: 0,
              repoIds: ['ghost'],
              excluded: [],
              createdAt: 0,
            },
          ],
        },
        null,
      ),
    );
    expect(errorCode(await h.service.load())).toBe('ParseError');
    expect(value(await h.service.list())).toEqual([]);
    const backups = h.store.writes.filter((w) =>
      w.name.startsWith(`${workspacesDocumentName}.corrupt-`),
    );
    expect(backups).toHaveLength(1);
    const backup = value(await h.store.read(backups[0]?.name ?? ''));
    expect(backup?.doc).toMatchObject({ workspaces: [{ id: 'x', repoIds: ['ghost'] }] });
    value(await h.service.create({ name: 'Fresh' }));
    expect(h.logger.records.some((r) => r.level === 'warn')).toBe(true);
  });
  it('never overwrites a document the store cannot parse', async () => {
    const h = harness();
    h.store.seedRaw(workspacesDocumentName, '{ not json');
    expect(errorCode(await h.service.load())).toBe('ParseError');
    expect(errorCode(await h.service.create({ name: 'x' }))).toBe('ParseError');
    expect(h.store.writes.filter((w) => w.name === workspacesDocumentName)).toEqual([]);
  });
  it('refuses to overwrite a newer document', async () => {
    const h = harness();
    value(await h.store.write(workspacesDocumentName, { schemaVersion: 99 }, null));
    expect(errorCode(await h.service.load())).toBe('Unsupported');
    expect(errorCode(await h.service.create({ name: 'x' }))).toBe('Unsupported');
  });
  it('propagates store failures and works before load()', async () => {
    const h = harness();
    expect(errorCode(await h.service.create({ name: 'Early' }))).toBeUndefined();
    h.store.failNext(
      'write',
      AppError.create({ code: 'Io', message: { key: 'k', fallback: 'disk' } }),
    );
    expect(errorCode(await h.service.create({ name: 'Second' }))).toBe('Io');
    expect(value(await h.service.list())).toHaveLength(1);
  });
});

describe('WorkspaceService: bulk guard', () => {
  it('needs sessions and a known workspace', async () => {
    const noSessions = await ready({ sessions: undefined });
    expect(errorCode(await noSessions.service.bulk('open', 'w'))).toBe('Unsupported');
    const h = await ready();
    expect(errorCode(await h.service.bulk('open', 'zz'))).toBe('NotFound');
  });
});
